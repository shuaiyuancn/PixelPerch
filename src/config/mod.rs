//! Configuration: types, defaults, parsing and live-reload holder.
//!
//! The config file is `<exe dir>\data\config.toml`. Every key is optional;
//! an empty file means "all defaults". Unknown keys are errors so typos are
//! reported instead of silently ignored.

pub mod watch;

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Deserializer};

/// Consumes any TOML value for a dropped tab's config section so old config
/// files load quietly without triggering `deny_unknown_fields`.
#[derive(Clone, Debug, Default, PartialEq)]
struct DroppedSection;

impl<'de> Deserialize<'de> for DroppedSection {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        serde::de::IgnoredAny::deserialize(d)?;
        Ok(DroppedSection)
    }
}

/// An RGBA colour, written in the config as `"#RRGGBB"` or `"#RRGGBBAA"`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Rgba(pub u8, pub u8, pub u8, pub u8);

impl Rgba {
    pub fn parse(s: &str) -> Option<Rgba> {
        let hex = s.strip_prefix('#')?;
        if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        match hex.len() {
            6 => Some(Rgba(byte(0)?, byte(2)?, byte(4)?, 0xFF)),
            8 => Some(Rgba(byte(0)?, byte(2)?, byte(4)?, byte(6)?)),
            _ => None,
        }
    }

    /// Formats as `"#RRGGBB"` when opaque, else `"#RRGGBBAA"`.
    pub fn to_hex(self) -> String {
        if self.3 == 0xFF {
            format!("#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.0, self.1, self.2, self.3)
        }
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Rgba::parse(&s).ok_or_else(|| {
            serde::de::Error::custom(format!("invalid colour {s:?}, expected \"#RRGGBB\" or \"#RRGGBBAA\""))
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum FollowMode {
    #[default]
    Follow,
    Primary,
    Fixed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    Floating,
    /// Flush with the top edge, with curved shoulders (like a laptop notch).
    #[default]
    Hanging,
}

/// What the closed island shows while nothing is going on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Idle {
    /// A small pill with the time and the day.
    #[default]
    Clock,
    /// Only the thin line at the top edge.
    Line,
    /// The empty pill.
    Pill,
}

/// What the collapsed island does when a maximized window is under it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Dodge {
    /// Shrink to a thin line at the top edge; grows back on hover.
    #[default]
    Slim,
    /// Stay as the normal pill.
    Off,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Backdrop {
    #[default]
    Glass,
    Solid,
}

/// Interface size percentage limits and step (`[general] scale`).
pub const SCALE_MIN: u16 = 80;
pub const SCALE_MAX: u16 = 150;
pub const SCALE_STEP: u16 = 10;
pub const SCALE_DEFAULT: u16 = 100;

/// Effective DIP-to-pixel scale: the monitor's DPI scale multiplied by
/// `[general] scale` / 100.
pub fn effective_scale(dpi_scale: f32, scale_pct: u16) -> f32 {
    dpi_scale * (scale_pct as f32 / 100.0)
}

fn deserialize_scale<'de, D: Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    let v = i64::deserialize(d)?;
    if (SCALE_MIN as i64..=SCALE_MAX as i64).contains(&v) && v % SCALE_STEP as i64 == 0 {
        Ok(v as u16)
    } else {
        Err(serde::de::Error::custom(format!("invalid scale {v}, expected {SCALE_MIN} to {SCALE_MAX} in steps of {SCALE_STEP}")))
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    pub start_with_windows: bool,
    /// Ignored quietly so old config files keep loading.
    #[serde(rename = "updates")]
    _updates: DroppedSection,
    /// The tray (notification area) icon. Off: the commands it offers stay on
    /// the dock's right-click menu.
    pub show_tray_icon: bool,
    pub follow: FollowMode,
    pub fixed_monitor: Option<String>,
    /// The words' language: `system` (Windows' own), or `en`, `pt-BR`,
    /// `zh-CN`, `es`, `fr`, `de`, `hi`, `ja`, `ko`, `ru`, `vi`, `tr`. Anything else
    /// follows Windows too.
    pub language: String,
    /// Interface size as a percentage (80 to 150 in steps of 10): scales the
    /// island, the dock and the Settings window together.
    #[serde(deserialize_with = "deserialize_scale")]
    pub scale: u16,
}

impl Default for General {
    fn default() -> Self {
        Self {
            start_with_windows: true,
            _updates: DroppedSection,
            show_tray_icon: true,
            follow: FollowMode::Follow,
            fixed_monitor: None,
            language: crate::i18n::SYSTEM.to_string(),
            scale: SCALE_DEFAULT,
        }
    }
}

/// Default thin-line glow colours (`[island]`).
pub const LINE_LISTENING_COLOUR: Rgba = Rgba(0xFF, 0x3B, 0x30, 0xFF);
pub const LINE_WAITING_COLOUR: Rgba = Rgba(0xFF, 0x95, 0x00, 0xFF);

/// Island geometry. All sizes are in DIPs (scaled by monitor DPI at runtime).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IslandCfg {
    pub shape: Shape,
    pub collapsed_w: f32,
    pub collapsed_h: f32,
    pub expanded_w: f32,
    pub expanded_h: f32,
    pub radius_collapsed: f32,
    pub radius_expanded: f32,
    /// Gap from the top edge; ignored when `shape = "hanging"`.
    pub top_offset: f32,
    pub collapse_delay_ms: u32,
    /// How long the pointer must rest on the closed island before it opens.
    pub hover_delay_ms: u32,
    pub hide_in_fullscreen: bool,
    pub dodge: Dodge,
    pub idle: Idle,
    pub slim_w: f32,
    pub slim_h: f32,
    /// Colour of the idle thin line (`#RRGGBB`); unset keeps the theme's look.
    pub line_colour: Option<Rgba>,
    /// Glow colour of the thin line while Listen is transcribing (`#RRGGBB`).
    pub line_listening_colour: Rgba,
    /// Glow colour of the thin line while a Claude Code session waits (`#RRGGBB`).
    pub line_waiting_colour: Rgba,
    /// The closed island in its theme's colour, solid: what is behind it
    /// doesn't show through (the music's colour still does).
    pub solid: bool,
    /// The closed island stays a thin line while music plays too.
    pub music_line: bool,
    /// While music plays, the closed island is wider and shows the song's
    /// title and artist between the cover and the bars (#47).
    pub music_title: bool,
    /// Windows keeps a strip at the top free for the island, so maximised
    /// and snapped windows stop below it (#28).
    pub reserve: bool,
}

impl Default for IslandCfg {
    fn default() -> Self {
        Self {
            shape: Shape::Hanging,
            collapsed_w: 200.0,
            collapsed_h: 34.0,
            expanded_w: 560.0,
            expanded_h: 260.0,
            radius_collapsed: 17.0,
            radius_expanded: 28.0,
            top_offset: 8.0,
            collapse_delay_ms: 350,
            hover_delay_ms: 250,
            hide_in_fullscreen: true,
            dodge: Dodge::Slim,
            idle: Idle::Clock,
            slim_w: 120.0,
            slim_h: 6.0,
            line_colour: None,
            line_listening_colour: LINE_LISTENING_COLOUR,
            line_waiting_colour: LINE_WAITING_COLOUR,
            solid: false,
            music_line: false,
            music_title: false,
            reserve: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Theme {
    pub backdrop: Backdrop,
    pub tint: Rgba,
    pub text: Rgba,
    pub subtext: Rgba,
    pub accent: Rgba,
}

const ACCENT: Rgba = Rgba(0x2B, 0xE4, 0xEA, 0xFF);
const WHITE: Rgba = Rgba(0xFF, 0xFF, 0xFF, 0xFF);
const WHITE_DIM: Rgba = Rgba(0xFF, 0xFF, 0xFF, 0x99);
const INK: Rgba = Rgba(0x1C, 0x1C, 0x1E, 0xFF);
const INK_DIM: Rgba = Rgba(0x1C, 0x1C, 0x1E, 0x99);

impl Default for Theme {
    /// A dark glass theme; user themes fill missing fields from this.
    fn default() -> Self {
        Self {
            backdrop: Backdrop::Glass,
            tint: Rgba(0x1C, 0x1C, 0x1E, 0x80),
            text: WHITE,
            subtext: WHITE_DIM,
            accent: ACCENT,
        }
    }
}

/// Every tab, in the usual order.
pub const PANELS: [&str; 8] = [
    "lofi", "claude", "listen", "calendar", "mail", "notes", "shelf", "notifications",
];

/// Which tabs there were when `panels` was written.
pub const PANELS_VERSION: u32 = 6;

/// Tabs that came later, and with which version.
const LATER_PANELS: [(&str, u32); 6] = [("notes", 1), ("shelf", 1), ("mail", 3), ("lofi", 4), ("claude", 5), ("listen", 6)];

/// `list` with the tab `name` after the one it usually comes after (or the
/// next one before that which is there).
pub fn with_panel(list: &[String], name: &str) -> Vec<String> {
    let mut out: Vec<String> = list.iter().filter(|p| p.as_str() != name).cloned().collect();
    let before = PANELS.iter().position(|p| *p == name).unwrap_or(PANELS.len());
    let at = PANELS[..before].iter().rev().find_map(|b| out.iter().position(|p| p == b)).map_or(0, |i| i + 1);
    out.insert(at, name.to_string());
    out
}

/// The theme whose colours come from the desktop's picture.
pub const WALLPAPER_THEME: &str = "wallpaper";

/// Those colours, once the picture has been looked at.
static FROM_WALLPAPER: Mutex<Option<Theme>> = Mutex::new(None);

/// Keeps them for every config read from now on; whether they are new.
pub fn set_wallpaper_theme(t: Theme) -> bool {
    let mut kept = FROM_WALLPAPER.lock().unwrap_or_else(|e| e.into_inner());
    let new = kept.as_ref() != Some(&t);
    *kept = Some(t);
    new
}

fn wallpaper_theme() -> Theme {
    FROM_WALLPAPER.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// In the order Settings shows them.
fn builtin_themes() -> [(&'static str, Theme); 11] {
    let solid = |tint| Theme { backdrop: Backdrop::Solid, tint, ..Theme::default() };
    let glass = |(r, g, b), accent| Theme { tint: Rgba(r, g, b, 0xB8), accent, ..Theme::default() };
    [
        (WALLPAPER_THEME, wallpaper_theme()),
        ("glass", Theme::default()),
        // Glass in greys only: no colour at all.
        ("mono", Theme { tint: Rgba(0x1C, 0x1C, 0x1E, 0xB8), accent: Rgba(0xE5, 0xE5, 0xEA, 0xFF), ..Theme::default() }),
        ("black", solid(Rgba(0x00, 0x00, 0x00, 0xFF))),
        ("graphite", solid(Rgba(0x2B, 0x2B, 0x2E, 0xFF))),
        (
            "light",
            Theme {
                backdrop: Backdrop::Glass,
                tint: Rgba(0xF2, 0xF2, 0xF7, 0xB3),
                text: INK,
                subtext: INK_DIM,
                accent: ACCENT,
            },
        ),
        ("ocean", glass((0x0B, 0x25, 0x3B), Rgba(0x66, 0xCC, 0xFF, 0xFF))),
        ("forest", glass((0x0F, 0x29, 0x1C), Rgba(0x83, 0xE3, 0xA2, 0xFF))),
        ("sunset", glass((0x35, 0x18, 0x14), Rgba(0xFF, 0xA5, 0x6E, 0xFF))),
        ("rose", glass((0x34, 0x13, 0x28), Rgba(0xFF, 0x98, 0xC8, 0xFF))),
        ("violet", glass((0x22, 0x18, 0x3A), Rgba(0xBE, 0xA6, 0xFF, 0xFF))),
    ]
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PopupsCfg {
    pub volume: bool,
    pub mic: bool,
    pub caps_lock: bool,
    pub brightness: bool,
    pub bluetooth: bool,
    /// A Bluetooth device went away (#74). Off at first: devices leave on
    /// every sleep.
    pub bluetooth_gone: bool,
    pub notifications: bool,
    /// A Wi-Fi network joined or left (#74). Off at first: waking from sleep
    /// leaves and joins it again.
    pub wifi: bool,
    pub duration_ms: u32,
}

impl Default for PopupsCfg {
    fn default() -> Self {
        Self { volume: true, mic: true, caps_lock: true, brightness: true, bluetooth: true, bluetooth_gone: false, notifications: true, wifi: false, duration_ms: 1500 }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LofiMood {
    #[default]
    Focus,
    Chill,
    Sleepy,
}

impl LofiMood {
    pub fn name(self) -> &'static str {
        match self {
            LofiMood::Focus => "focus",
            LofiMood::Chill => "chill",
            LofiMood::Sleepy => "sleepy",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LofiCfg {
    pub mood: LofiMood,
    /// Playback volume percentage (0..=100).
    pub volume: u32,
    pub crackle: bool,
    pub rain: bool,
}

impl Default for LofiCfg {
    fn default() -> Self {
        Self { mood: LofiMood::Focus, volume: 75, crackle: true, rain: false }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CalendarCfg {
    /// A note on the island shortly before a followed calendar's events.
    pub notes: bool,
}

impl Default for CalendarCfg {
    fn default() -> Self {
        Self { notes: true }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct MailCfg {
    /// Path to `gws.exe`; searched on `PATH` when absent.
    pub gws: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotificationsCfg {
    pub enabled: bool,
    pub muted_apps: Vec<String>,
    /// Pops up also for apps whose banners are off in Windows, so they
    /// show only on the island (#24).
    pub without_banners: bool,
}

impl Default for NotificationsCfg {
    fn default() -> Self {
        Self { enabled: true, muted_apps: Vec::new(), without_banners: false }
    }
}

/// Which monitors get a taskbar.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BarMonitors {
    #[default]
    All,
    Primary,
}

/// Which screen edge the taskbar sits on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BarEdge {
    /// The same edge as Windows' own taskbar.
    #[default]
    Auto,
    Bottom,
    Top,
    Left,
    Right,
}

/// When the dock tucks itself into its edge. (It always makes way for a
/// fullscreen app.)
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BarHide {
    /// Never: maximised windows stop beside it.
    Off,
    /// While a window is maximised, or snapped under the dock.
    #[default]
    Maximized,
    /// Always, until the pointer calls it.
    Always,
}

/// What a click on the dock's battery opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BatteryOpens {
    /// The island's quick controls.
    #[default]
    Island,
    /// Windows' own quick settings.
    Windows,
}

/// How long the dock is (#21).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BarWidth {
    /// As long as what is on it.
    #[default]
    Fit,
    /// The screen's whole edge, flat, like Windows' taskbar.
    Full,
    /// Full while a window on its screen is maximised; fitted otherwise.
    Maximized,
}

/// When the dock has a quick settings button (#33).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum QuickButton {
    /// In the battery's place, on PCs without one.
    #[default]
    Auto,
    Always,
    Never,
}

impl QuickButton {
    pub fn shows(self, has_battery: bool) -> bool {
        match self {
            QuickButton::Auto => !has_battery,
            QuickButton::Always => true,
            QuickButton::Never => false,
        }
    }
}

/// The Start button's colours (#21).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum StartLogo {
    /// In the accent colour, like the rest of PixelPerch.
    #[default]
    Accent,
    /// Windows' own blue.
    Windows,
}

/// How fast the dock moves: its springs, fades and growing icons.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BarSpeed {
    Calm,
    #[default]
    Normal,
    Quick,
}

impl BarSpeed {
    /// How long its animations take next to the usual ones.
    pub fn pace(self) -> f32 {
        match self {
            BarSpeed::Calm => 1.5,
            BarSpeed::Normal => 1.0,
            BarSpeed::Quick => 0.6,
        }
    }
}

/// Which running apps each screen's dock shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BarApps {
    #[default]
    All,
    /// Only those with a window on that screen (and the pinned ones).
    Screen,
}

/// How the dock meets its screen edge.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BarShape {
    /// Hangs flush from the edge with curved shoulders, like the island's notch.
    #[default]
    Notch,
    /// A rounded pill floating `gap` away from the edge.
    Island,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TaskbarCfg {
    /// Replace Windows' taskbar with ours (hides Windows' while on).
    pub enabled: bool,
    /// Draw our bars over Windows' taskbar without hiding it or taking over
    /// its jobs: for checking the look only.
    pub preview: bool,
    pub monitors: BarMonitors,
    pub shape: BarShape,
    pub edge: BarEdge,
    /// Off: the dock stays, and maximised windows stop beside it.
    pub autohide: bool,
    /// With `autohide` off: maximised windows fill the screen, and the dock
    /// floats over them.
    pub under: bool,
    /// When it hides, with `autohide` on.
    pub hide: BarHide,
    pub apps: BarApps,
    /// Unread notifications counted on the app icons.
    pub badges: bool,
    /// Icons grow under the pointer.
    pub zoom: bool,
    /// How fast it moves.
    pub speed: BarSpeed,
    /// A thin strip at the end that shows the desktop.
    pub desktop: bool,
    /// The short line on that strip; it lights up under the pointer either way.
    pub desktop_line: bool,
    /// The button for Windows' search, after Start.
    pub search: bool,
    /// The microphone's button; a click opens its settings.
    pub mic: bool,
    /// The network's button; a click shows its speed.
    pub network: bool,
    /// The network's speed always shows beside its icon, not only on a click.
    pub net_speed: bool,
    /// The speaker's button; a click opens the volume, the wheel turns it (#37).
    pub sound: bool,
    /// The quick settings button; a click does what the battery's does.
    pub quick: QuickButton,
    /// What a click on the battery opens.
    pub battery: BatteryOpens,
    /// The keyboard language, when there is more than one (#21).
    pub language: bool,
    /// The Start button's colours.
    pub start_logo: StartLogo,
    /// The Start button on the dock; off, the Windows key still opens Start (#40).
    pub start: bool,
    /// Fitted to its contents, or the screen's whole width (#21).
    pub width: BarWidth,
    /// The time and date on the dock too (the notch shows them when idle).
    pub clock: bool,
    /// The mouse wheel over the dock turns the volume.
    pub wheel_volume: bool,
    /// Dock thickness in DIPs (32..=72): its height, or its width on a side edge.
    pub height: f32,
    /// Gap between the dock and the screen edge in DIPs (0..=24).
    pub gap: f32,
    /// The app icons' size in percent (100..=150).
    pub icons: f32,
    /// Pinned apps: paths or `shell:AppsFolder\<id>`. Absent until imported
    /// once from Windows' own pins.
    pub pinned: Option<Vec<String>>,
    /// Windows' own pins as the dock last saw them, so only pins made there
    /// since are added to the dock (#30).
    pub windows_pins: Option<Vec<String>>,
    /// The tray icons on the dock in the order they were dragged into (#34).
    pub tray_order: Vec<String>,
}

impl Default for TaskbarCfg {
    fn default() -> Self {
        Self {
            enabled: false,
            preview: false,
            monitors: BarMonitors::All,
            shape: BarShape::Notch,
            edge: BarEdge::Auto,
            autohide: true,
            under: false,
            hide: BarHide::Maximized,
            apps: BarApps::All,
            badges: true,
            zoom: true,
            speed: BarSpeed::Normal,
            desktop: false,
            desktop_line: true,
            search: true,
            mic: true,
            network: true,
            net_speed: false,
            sound: true,
            quick: QuickButton::Auto,
            battery: BatteryOpens::Island,
            language: true,
            start_logo: StartLogo::Accent,
            start: true,
            width: BarWidth::Fit,
            clock: false,
            wheel_volume: false,
            height: 48.0,
            gap: 8.0,
            icons: 100.0,
            pinned: None,
            windows_pins: None,
            tray_order: Vec::new(),
        }
    }
}

impl TaskbarCfg {
    /// Whether maximised windows stop beside the dock: it stays, and isn't
    /// floated over them.
    pub fn keeps_room(&self) -> bool {
        self.hiding() == BarHide::Off && !self.under
    }

    pub fn hiding(&self) -> BarHide {
        if self.autohide { self.hide } else { BarHide::Off }
    }

    pub fn height_dip(&self) -> f32 {
        self.height.clamp(32.0, 72.0)
    }

    /// How much larger than usual the app icons are drawn (1..=1.5).
    pub fn icon_scale(&self) -> f32 {
        self.icons.clamp(100.0, 150.0) / 100.0
    }

    /// The space between the dock and its edge: none for a notch.
    pub fn gap_dip(&self) -> f32 {
        match self.shape {
            BarShape::Notch => 0.0,
            BarShape::Island => self.gap.clamp(0.0, 24.0),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PreviewCfg {
    /// Space on a file in Explorer shows what is in it.
    pub enabled: bool,
}

impl Default for PreviewCfg {
    fn default() -> Self {
        Self { enabled: true }
    }
}

pub const LISTEN_DEFAULT_MODEL: &str = "gemini-3.5-transcribe";

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ListenCfg {
    /// Background microphone and speaker transcription. Off by default.
    pub enabled: bool,
    /// Gemini model used for transcription.
    pub model: String,
    /// Pinned microphone endpoint id; empty follows the system default.
    pub microphone: String,
    /// Pinned speaker endpoint id for loopback; empty follows the system default.
    pub speaker: String,
}

impl Default for ListenCfg {
    fn default() -> Self {
        Self {
            enabled: false,
            model: LISTEN_DEFAULT_MODEL.to_string(),
            microphone: String::new(),
            speaker: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClaudeCfg {
    /// Pop up on the island when a Claude Code session starts waiting for you.
    pub popup: bool,
}

impl Default for ClaudeCfg {
    fn default() -> Self {
        Self { popup: true }
    }
}

fn deserialize_volume_hotkeys<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<crate::window::hotkeys::Hotkey, u8>, D::Error> {
    let raw = BTreeMap::<String, i64>::deserialize(d)?;
    let mut out = BTreeMap::new();
    for (k, v) in raw {
        let key = crate::window::hotkeys::Hotkey::parse(&k).ok_or_else(|| {
            serde::de::Error::custom(format!("invalid hotkey {k:?}, expected something like \"f6\" or \"shift+f6\""))
        })?;
        if !(0..=100).contains(&v) {
            return Err(serde::de::Error::custom(format!("volume level {v} for {k:?} must be 0 to 100")));
        }
        if out.insert(key, v as u8).is_some() {
            return Err(serde::de::Error::custom(format!("duplicate hotkey {key}")));
        }
    }
    Ok(out)
}

fn deserialize_optional_hotkey<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<crate::window::hotkeys::Hotkey>, D::Error> {
    let s = String::deserialize(d)?;
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    crate::window::hotkeys::Hotkey::parse(trimmed).map(Some).ok_or_else(|| {
        serde::de::Error::custom(format!("invalid hotkey {s:?}, expected something like \"shift+f1\" or \"\""))
    })
}

fn deserialize_snippet_hotkeys<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<crate::window::hotkeys::Hotkey, String>, D::Error> {
    let raw = BTreeMap::<String, String>::deserialize(d)?;
    let mut out = BTreeMap::new();
    for (k, text) in raw {
        let key = crate::window::hotkeys::Hotkey::parse(&k).ok_or_else(|| {
            serde::de::Error::custom(format!("invalid hotkey {k:?}, expected something like \"ctrl+win+0\""))
        })?;
        if out.insert(key, text).is_some() {
            return Err(serde::de::Error::custom(format!("duplicate hotkey {key}")));
        }
    }
    Ok(out)
}

fn deserialize_remap_hotkeys<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<crate::window::hotkeys::Hotkey, crate::window::hotkeys::Hotkey>, D::Error> {
    let raw = BTreeMap::<String, String>::deserialize(d)?;
    let mut out = BTreeMap::new();
    for (from, to) in raw {
        let src = crate::window::hotkeys::Hotkey::parse_remap_source(&from).ok_or_else(|| {
            serde::de::Error::custom(format!("invalid remap key {from:?}, expected something like \"insert\" or \"capslock\""))
        })?;
        let dst = crate::window::hotkeys::Hotkey::parse(&to).ok_or_else(|| {
            serde::de::Error::custom(format!("invalid remap target {to:?}, expected something like \"ctrl+w\" or \"win+space\""))
        })?;
        if out.insert(src, dst).is_some() {
            return Err(serde::de::Error::custom(format!("duplicate hotkey {src}")));
        }
    }
    Ok(out)
}

/// Global hotkeys (`[hotkeys]`): fixed volume levels, Lofi play/pause,
/// Listen on/off, text snippets and key remaps.
#[derive(Clone, PartialEq)]
pub struct HotkeysCfg {
    /// Map of hotkey string to volume percentage (0..=100). Empty turns them off.
    pub volume: BTreeMap<crate::window::hotkeys::Hotkey, u8>,
    /// Hotkey to toggle Lofi playback. Empty string or `"off"` turns it off.
    pub lofi: Option<crate::window::hotkeys::Hotkey>,
    /// Hotkey to toggle Listen on or off. Empty string or `"off"` turns it off.
    pub listen: Option<crate::window::hotkeys::Hotkey>,
    /// Map of hotkey string to text typed into the active window. Empty by default.
    pub snippets: BTreeMap<crate::window::hotkeys::Hotkey, String>,
    /// Map of source hotkey to target chord sent instead. Empty turns them off.
    pub remap: BTreeMap<crate::window::hotkeys::Hotkey, crate::window::hotkeys::Hotkey>,
}

impl fmt::Debug for HotkeysCfg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let snippet_keys: Vec<_> = self.snippets.keys().collect();
        f.debug_struct("HotkeysCfg")
            .field("volume", &self.volume)
            .field("lofi", &self.lofi)
            .field("listen", &self.listen)
            // Never print snippet text in debug output.
            .field("snippets", &snippet_keys)
            .field("remap", &self.remap)
            .finish()
    }
}

impl Default for HotkeysCfg {
    fn default() -> Self {
        use crate::window::hotkeys::Hotkey;
        let mut volume = BTreeMap::new();
        for (k, level) in [("f6", 10), ("shift+f6", 30), ("f7", 60), ("shift+f7", 80)] {
            volume.insert(Hotkey::parse(k).expect("default volume hotkey is valid"), level);
        }
        let mut remap = BTreeMap::new();
        for (from, to) in [("insert", "ctrl+w"), ("capslock", "win+space")] {
            remap.insert(
                Hotkey::parse_remap_source(from).expect("default remap source is valid"),
                Hotkey::parse(to).expect("default remap target is valid"),
            );
        }
        Self {
            volume,
            lofi: Some(Hotkey::parse("shift+f1").expect("default lofi hotkey is valid")),
            listen: Some(Hotkey::parse("shift+f2").expect("default listen hotkey is valid")),
            snippets: BTreeMap::new(),
            remap,
        }
    }
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawHotkeysCfg {
    #[serde(deserialize_with = "deserialize_volume_hotkeys")]
    volume: BTreeMap<crate::window::hotkeys::Hotkey, u8>,
    #[serde(deserialize_with = "deserialize_optional_hotkey")]
    lofi: Option<crate::window::hotkeys::Hotkey>,
    #[serde(deserialize_with = "deserialize_optional_hotkey")]
    listen: Option<crate::window::hotkeys::Hotkey>,
    #[serde(deserialize_with = "deserialize_snippet_hotkeys")]
    snippets: BTreeMap<crate::window::hotkeys::Hotkey, String>,
    #[serde(deserialize_with = "deserialize_remap_hotkeys")]
    remap: BTreeMap<crate::window::hotkeys::Hotkey, crate::window::hotkeys::Hotkey>,
}

impl Default for RawHotkeysCfg {
    fn default() -> Self {
        let d = HotkeysCfg::default();
        Self { volume: d.volume, lofi: d.lofi, listen: d.listen, snippets: d.snippets, remap: d.remap }
    }
}

impl<'de> Deserialize<'de> for HotkeysCfg {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = RawHotkeysCfg::deserialize(d)?;
        let mut seen = std::collections::BTreeSet::new();
        for &key in raw.volume.keys() {
            seen.insert(key);
        }
        if let Some(key) = raw.lofi
            && !seen.insert(key)
        {
            return Err(serde::de::Error::custom(format!("duplicate hotkey {key}")));
        }
        if let Some(key) = raw.listen
            && !seen.insert(key)
        {
            return Err(serde::de::Error::custom(format!("duplicate hotkey {key}")));
        }
        for &key in raw.snippets.keys() {
            if !seen.insert(key) {
                return Err(serde::de::Error::custom(format!("duplicate hotkey {key}")));
            }
        }
        for &key in raw.remap.keys() {
            if !seen.insert(key) {
                return Err(serde::de::Error::custom(format!("duplicate hotkey {key}")));
            }
        }
        Ok(HotkeysCfg {
            volume: raw.volume,
            lofi: raw.lofi,
            listen: raw.listen,
            snippets: raw.snippets,
            remap: raw.remap,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub general: General,
    pub island: IslandCfg,
    pub theme: String,
    pub themes: BTreeMap<String, Theme>,
    pub panels: Vec<String>,
    /// `PANELS_VERSION` when `panels` was written: tabs that came later are
    /// added to it, those left out on purpose aren't.
    pub panels_version: u32,
    pub popups: PopupsCfg,
    pub lofi: LofiCfg,
    pub calendar: CalendarCfg,
    pub mail: MailCfg,
    pub notifications: NotificationsCfg,
    pub taskbar: TaskbarCfg,
    pub preview: PreviewCfg,
    pub claude: ClaudeCfg,
    pub listen: ListenCfg,
    pub hotkeys: HotkeysCfg,
    // Dropped tab sections: ignored quietly so old config files keep loading.
    music: DroppedSection,
    search: DroppedSection,
    ai: DroppedSection,
    todo: DroppedSection,
    widgets: DroppedSection,
    wallpaper: DroppedSection,
    wallpapers: DroppedSection,
    tools: DroppedSection,
    screenshots: DroppedSection,
    taskmgr: DroppedSection,
    screentime: DroppedSection,
    clipboard: DroppedSection,
    controls: DroppedSection,
}

impl Default for Config {
    fn default() -> Self {
        let mut c = Self {
            general: General::default(),
            island: IslandCfg::default(),
            theme: "glass".into(),
            themes: BTreeMap::new(),
            panels: PANELS.map(String::from).to_vec(),
            panels_version: 0,
            popups: PopupsCfg::default(),
            lofi: LofiCfg::default(),
            calendar: CalendarCfg::default(),
            mail: MailCfg::default(),
            notifications: NotificationsCfg::default(),
            taskbar: TaskbarCfg::default(),
            preview: PreviewCfg::default(),
            claude: ClaudeCfg::default(),
            listen: ListenCfg::default(),
            hotkeys: HotkeysCfg::default(),
            music: DroppedSection,
            search: DroppedSection,
            ai: DroppedSection,
            todo: DroppedSection,
            widgets: DroppedSection,
            wallpaper: DroppedSection,
            wallpapers: DroppedSection,
            tools: DroppedSection,
            screenshots: DroppedSection,
            taskmgr: DroppedSection,
            screentime: DroppedSection,
            clipboard: DroppedSection,
            controls: DroppedSection,
        };
        c.add_builtin_themes();
        c
    }
}

impl Config {
    /// Adds built-in themes that the user hasn't overridden.
    fn add_builtin_themes(&mut self) {
        for (name, theme) in builtin_themes() {
            self.themes.entry(name.to_string()).or_insert(theme);
        }
    }

    /// Every theme's name: the built-in ones, then the user's own.
    pub fn theme_names(&self) -> Vec<&str> {
        let built_in = builtin_themes().map(|(n, _)| n);
        let own = self.themes.keys().map(String::as_str).filter(|n| !built_in.contains(n));
        built_in.into_iter().chain(own).collect()
    }

    /// Adds the tabs that are newer than the user's list of them.
    fn add_later_panels(&mut self) {
        if self.panels.is_empty() {
            return;
        }
        for (name, since) in LATER_PANELS {
            if since > self.panels_version && !self.panels.iter().any(|p| p.eq_ignore_ascii_case(name)) {
                self.panels = with_panel(&self.panels, name);
            }
        }
    }

    /// The selected theme, or `glass` when the name is unknown.
    pub fn active_theme(&self) -> &Theme {
        self.themes
            .get(&self.theme)
            .or_else(|| self.themes.get("glass"))
            // `add_builtin_themes` always inserts "glass", so this cannot fail.
            .expect("built-in glass theme is always present")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConfigError {
    pub line: Option<usize>,
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(l) => write!(f, "config.toml line {l}: {}", self.message),
            None => write!(f, "config.toml: {}", self.message),
        }
    }
}

/// Parses config text. Missing keys take defaults; built-in themes are always present.
pub fn parse(text: &str) -> Result<Config, ConfigError> {
    let mut cfg: Config = toml::from_str(text).map_err(|e| ConfigError {
        line: e.span().map(|s| text[..s.start.min(text.len())].matches('\n').count() + 1),
        message: e.message().to_string(),
    })?;
    cfg.add_builtin_themes();
    cfg.add_later_panels();
    Ok(cfg)
}

/// `<dir of current exe>\data`, created if missing. Never under %APPDATA%,
/// except for the copy from the Store, which has its own folder there.
pub fn data_dir() -> PathBuf {
    // Windows made that one; after an uninstall it must not come back.
    if let Some(dir) = crate::store::folder() {
        return dir;
    }
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("data")));
    let dir = beside.unwrap_or_else(|| PathBuf::from("data"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.toml")
}

/// Holds the live config; a failed reload keeps the last good one.
pub struct ConfigHolder {
    pub current: Config,
}

impl ConfigHolder {
    pub fn reload(&mut self, text: &str) -> Result<(), ConfigError> {
        self.current = parse(text)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taskbar_defaults_off_48_all_monitors_not_imported() {
        let t = Config::default().taskbar;
        assert!(!t.enabled && !t.preview);
        assert_eq!((t.monitors, t.edge, t.height, t.pinned.clone()), (BarMonitors::All, BarEdge::Auto, 48.0, None));
    }

    #[test]
    fn an_island_dock_gap_defaults_to_8_and_is_clamped() {
        let island = TaskbarCfg { shape: BarShape::Island, ..TaskbarCfg::default() };
        assert_eq!(island.gap_dip(), 8.0);
        assert_eq!(TaskbarCfg { gap: 99.0, ..island }.gap_dip(), 24.0);
    }

    #[test]
    fn the_dock_hangs_flush_from_its_edge_by_default() {
        let t = TaskbarCfg::default();
        assert_eq!((t.shape, t.gap_dip()), (BarShape::Notch, 0.0));
        assert_eq!(parse("[taskbar]\nshape = \"island\"\n").unwrap().taskbar.shape, BarShape::Island);
    }

    #[test]
    fn the_dock_hides_over_maximised_windows_by_default() {
        assert_eq!(TaskbarCfg::default().hiding(), BarHide::Maximized);
        let hiding = |text: &str| parse(text).unwrap().taskbar.hiding();
        assert_eq!(hiding("[taskbar]\nhide = \"always\"\n"), BarHide::Always);
        assert_eq!(hiding("[taskbar]\nautohide = false\nhide = \"always\"\n"), BarHide::Off);
    }

    #[test]
    fn edge_parses_and_defaults_to_auto() {
        assert_eq!(TaskbarCfg::default().edge, BarEdge::Auto);
        assert_eq!(parse("[taskbar]\nedge = \"left\"\n").unwrap().taskbar.edge, BarEdge::Left);
    }

    #[test]
    fn the_dock_fits_its_apps_until_chosen_otherwise() {
        assert_eq!(TaskbarCfg::default().width, BarWidth::Fit);
        for (text, w) in [("fit", BarWidth::Fit), ("full", BarWidth::Full), ("maximized", BarWidth::Maximized)] {
            assert_eq!(parse(&format!("[taskbar]\nwidth = \"{text}\"\n")).unwrap().taskbar.width, w);
        }
    }

    #[test]
    fn the_keyboard_language_shows_and_start_keeps_the_accent_until_chosen() {
        let t = TaskbarCfg::default();
        assert!(t.language);
        assert_eq!(t.start_logo, StartLogo::Accent);
        let c = parse("[taskbar]\nlanguage = false\nstart_logo = \"windows\"\n").unwrap();
        assert!(!c.taskbar.language);
        assert_eq!(c.taskbar.start_logo, StartLogo::Windows);
    }

    #[test]
    fn wifi_popups_are_off_until_chosen() {
        // Waking from sleep drops and finds the network again: two popups.
        assert!(!PopupsCfg::default().wifi);
        assert!(PopupsCfg::default().bluetooth);
        // A device going away is new (#74): asked for, not given to everyone.
        assert!(!PopupsCfg::default().bluetooth_gone);
    }

    #[test]
    fn the_docks_speed_and_show_desktop_are_read() {
        let d = TaskbarCfg::default();
        assert_eq!((d.speed, d.desktop), (BarSpeed::Normal, false));
        let c = parse("[taskbar]
speed = \"calm\"
desktop = true
").unwrap();
        assert_eq!((c.taskbar.speed, c.taskbar.desktop), (BarSpeed::Calm, true));
        assert_eq!(parse("[taskbar]
speed = \"quick\"
").unwrap().taskbar.speed, BarSpeed::Quick);
        assert!(BarSpeed::Calm.pace() > BarSpeed::Normal.pace() && BarSpeed::Normal.pace() > BarSpeed::Quick.pace());
        assert_eq!(BarSpeed::Normal.pace(), 1.0);
    }

    #[test]
    fn the_quick_settings_button_takes_the_place_of_a_missing_battery_unless_told() {
        let t = parse("").unwrap().taskbar;
        assert_eq!(t.quick, QuickButton::Auto);
        assert_eq!((QuickButton::Auto.shows(true), QuickButton::Auto.shows(false)), (false, true));
        assert_eq!((QuickButton::Always.shows(true), QuickButton::Never.shows(false)), (true, false));
        let always = parse("[taskbar]\nquick = \"always\"\n").unwrap().taskbar;
        assert_eq!(always.quick, QuickButton::Always);
    }

    #[test]
    fn taskbar_section_parses() {
        let c = parse("[taskbar]\nenabled = true\nmonitors = \"primary\"\ngap = 4\nheight = 100\npinned = ['C:\\x.exe']\n").unwrap();
        assert!(c.taskbar.enabled);
        assert_eq!((c.taskbar.monitors, c.taskbar.gap), (BarMonitors::Primary, 4.0));
        assert_eq!(c.taskbar.height_dip(), 72.0);
        assert_eq!(c.taskbar.pinned, Some(vec!["C:\\x.exe".to_string()]));
    }

    #[test]
    fn the_new_dock_and_island_options_default_to_todays_look() {
        let d = parse("").unwrap();
        assert!(d.taskbar.desktop_line, "Show desktop keeps its line");
        assert!(!d.taskbar.under, "maximised windows stop beside a dock that stays");
        assert!(!d.taskbar.wheel_volume, "the wheel over the dock does nothing");
        assert!(!d.island.music_line, "music shows on the closed island");
        let c = parse("[taskbar]\ndesktop_line = false\nunder = true\nwheel_volume = true\n[island]\nmusic_line = true").unwrap();
        assert!(!c.taskbar.desktop_line && c.taskbar.under && c.taskbar.wheel_volume && c.island.music_line);
    }

    #[test]
    fn only_a_dock_that_stays_and_is_not_floated_over_keeps_room() {
        let room = |toml: &str| parse(toml).unwrap().taskbar.keeps_room();
        assert!(!room(""), "auto-hide gives windows the whole screen");
        assert!(room("[taskbar]\nautohide = false"));
        assert!(!room("[taskbar]\nautohide = false\nunder = true"));
    }

    #[test]
    fn the_battery_opens_the_island_unless_windows_is_chosen() {
        assert_eq!(parse("").unwrap().taskbar.battery, BatteryOpens::Island);
        assert_eq!(parse("[taskbar]\nbattery = \"windows\"").unwrap().taskbar.battery, BatteryOpens::Windows);
    }

    #[test]
    fn the_tray_icon_shows_until_it_is_turned_off() {
        assert!(parse("").unwrap().general.show_tray_icon);
        assert!(!parse("[general]\nshow_tray_icon = false\n").unwrap().general.show_tray_icon);
    }

    #[test]
    fn the_language_follows_windows_unless_chosen() {
        assert_eq!(parse("").unwrap().general.language, "system");
        assert_eq!(parse("[general]\nlanguage = \"pt-BR\"").unwrap().general.language, "pt-BR");
        // A language we don't have isn't an error: it follows Windows.
        let odd = parse("[general]\nlanguage = \"tlh\"").expect("unknown language still loads");
        assert_eq!(crate::i18n::resolve(&odd.general.language, "ja-JP"), crate::i18n::Lang::Ja);
        assert!(parse("[general]\nlanguage = 3").is_err());
    }

    #[test]
    fn empty_text_gives_defaults() {
        let c = parse("").unwrap();
        assert_eq!(c.panels, PANELS);
        assert_eq!(c.theme, "glass");
        assert_eq!(c.island.collapsed_w, 200.0);
        assert_eq!(c.island.shape, Shape::Hanging);
    }

    #[test]
    fn new_tabs_join_an_older_list_once() {
        let panels = |text: &str| parse(text).unwrap().panels;
        assert_eq!(panels("panels = [\"calendar\", \"notifications\"]"), ["lofi", "claude", "listen", "calendar", "mail", "notes", "shelf", "notifications"]);
        assert_eq!(panels("panels = [\"calendar\"]\npanels_version = 1"), ["lofi", "claude", "listen", "calendar", "mail"]);
        assert_eq!(panels("panels = [\"calendar\"]\npanels_version = 3"), ["lofi", "claude", "listen", "calendar"]);
        assert_eq!(panels("panels = [\"calendar\"]\npanels_version = 4"), ["claude", "listen", "calendar"]);
        assert_eq!(panels("panels = [\"calendar\"]\npanels_version = 5"), ["listen", "calendar"]);
        assert_eq!(panels("panels = [\"calendar\"]\npanels_version = 6"), ["calendar"]);
    }

    #[test]
    fn dropped_tabs_and_their_config_sections_are_ignored_quietly() {
        let toml = r#"
panels = ["music", "lofi", "todo"]
panels_version = 6

[search]
key = "alt+space"

[music]
lyrics = true
tint = true
player = "Spotify.exe"

[ai]
hidden = ["chatgpt"]

[todo]
anything = 1

[widgets]
place = "London"
units = "celsius"

[wallpaper]
foo = "bar"

[wallpapers]
daily = true
from = "bing"

[tools]
foo = true

[screenshots]
key = "ctrl+printscreen"
copy = true

[taskmgr]
rows = 8
sort = "cpu"

[screentime]
enabled = true

[clipboard]
enabled = true
max_items = 200

[controls]
foo = 1
"#;
        let cfg = parse(toml).expect("old config with dropped tabs and sections loads without error");
        assert_eq!(crate::panels::panel_order(&cfg.panels), vec![crate::panels::PanelId::Lofi]);
    }

    #[test]
    fn old_general_updates_key_is_ignored_quietly() {
        let cfg = parse("[general]\nupdates = true\n").expect("config with [general] updates = true loads without error");
        assert_eq!(cfg, Config::default());
        assert!(parse("[general]\nupdates = false\n").is_ok());
    }

    #[test]
    fn listen_config_defaults_off_and_rejects_unknown_keys() {
        let d = parse("").unwrap().listen;
        assert!(!d.enabled);
        assert_eq!(d.model, LISTEN_DEFAULT_MODEL);
        assert_eq!(d.microphone, "");
        assert_eq!(d.speaker, "");

        let custom = parse(
            "[listen]\nenabled = true\nmodel = \"gemini-3.5-transcribe\"\nmicrophone = \"mic-id\"\nspeaker = \"spk-id\"\n",
        )
        .unwrap()
        .listen;
        assert!(custom.enabled);
        assert_eq!(custom.model, "gemini-3.5-transcribe");
        assert_eq!(custom.microphone, "mic-id");
        assert_eq!(custom.speaker, "spk-id");

        assert!(parse("[listen]\nunknown_key = true\n").is_err());
    }

    #[test]
    fn mail_gws_path_is_optional_in_config() {
        assert_eq!(parse("").unwrap().mail.gws, None);
        assert_eq!(parse("[mail]\ngws = 'C:\\tools\\gws.exe'\n").unwrap().mail.gws.as_deref(), Some(r"C:\tools\gws.exe"));
    }

    #[test]
    fn lofi_config_uses_defaults_and_rejects_unknown_keys() {
        let d = parse("").unwrap().lofi;
        assert_eq!(d, LofiCfg { mood: LofiMood::Focus, volume: 75, crackle: true, rain: false });

        let custom = parse("[lofi]\nmood = \"sleepy\"\nvolume = 40\ncrackle = false\nrain = true").unwrap().lofi;
        assert_eq!(custom, LofiCfg { mood: LofiMood::Sleepy, volume: 40, crackle: false, rain: true });

        let partial = parse("[lofi]\nmood = \"chill\"").unwrap().lofi;
        assert_eq!(partial, LofiCfg { mood: LofiMood::Chill, volume: 75, crackle: true, rain: false });

        assert!(parse("[lofi]\nmood = \"metal\"").is_err());
        assert!(parse("[lofi]\nunknown_key = true").is_err());
    }

    #[test]
    fn claude_popup_is_on_until_turned_off() {
        assert!(parse("").unwrap().claude.popup);
        assert!(!parse("[claude]\npopup = false\n").unwrap().claude.popup);
    }

    #[test]
    fn user_theme_overrides_builtin_and_builtins_remain() {
        let c = parse("[themes.black]\nbackdrop=\"solid\"\ntint=\"#101010\"").unwrap();
        assert_eq!(c.themes["black"].tint, Rgba(0x10, 0x10, 0x10, 0xFF));
        assert!(c.themes.contains_key("glass"));
    }

    #[test]
    fn themes_are_listed_built_in_ones_first() {
        let c = parse("[themes.aqua]\ntint=\"#101010\"").unwrap();
        let names = c.theme_names();
        assert_eq!((names[0], names[1], *names.last().unwrap()), ("wallpaper", "glass", "aqua"));
        assert_eq!(names.len(), c.themes.len());
        assert_eq!(parse("theme = \"ocean\"").unwrap().active_theme().accent, Rgba(0x66, 0xCC, 0xFF, 0xFF));
    }

    #[test]
    fn unknown_key_is_error_with_line() {
        let e = parse("theme = \"glass\"\ntheem = \"x\"").unwrap_err();
        assert_eq!(e.line, Some(2));
    }

    #[test]
    fn bad_color_is_error() {
        assert!(parse("[themes.x]\ntint=\"blue\"").is_err());
    }

    #[test]
    fn thin_line_colours_default_parse_and_reject_bad_values() {
        let d = parse("").unwrap().island;
        assert_eq!(d.line_colour, None);
        assert_eq!(d.line_listening_colour, Rgba(0xFF, 0x3B, 0x30, 0xFF));
        assert_eq!(d.line_waiting_colour, Rgba(0xFF, 0x95, 0x00, 0xFF));
        assert_eq!(d.line_listening_colour.to_hex(), "#FF3B30");
        assert_eq!(d.line_waiting_colour.to_hex(), "#FF9500");
        assert_eq!(Rgba(0x12, 0x34, 0x56, 0x80).to_hex(), "#12345680");

        let custom = parse(
            "[island]\nline_colour = \"#2BE4EA\"\nline_listening_colour = \"#cc2233\"\nline_waiting_colour = \"#ffaa00\"\n",
        )
        .unwrap()
        .island;
        assert_eq!(custom.line_colour, Some(Rgba(0x2B, 0xE4, 0xEA, 0xFF)));
        assert_eq!(custom.line_listening_colour, Rgba(0xCC, 0x22, 0x33, 0xFF));
        assert_eq!(custom.line_waiting_colour, Rgba(0xFF, 0xAA, 0x00, 0xFF));

        for key in ["line_colour", "line_listening_colour", "line_waiting_colour"] {
            for bad in ["red", "#123", "FF3B30", "#GGGGGG", ""] {
                let err = parse(&format!("[island]\n{key} = \"{bad}\"\n")).unwrap_err();
                assert_eq!(err.line, Some(2), "{key} = {bad:?} should fail on line 2");
            }
        }
    }

    #[test]
    fn reload_keeps_last_good_on_error() {
        let mut h = ConfigHolder { current: parse("theme=\"black\"").unwrap() };
        assert!(h.reload("theme = ").is_err());
        assert_eq!(h.current.theme, "black");
    }

    #[test]
    fn island_defaults_include_hover_dwell_and_slim_dodge() {
        let i = parse("").unwrap().island;
        assert_eq!(i.hover_delay_ms, 250);
        assert_eq!(i.dodge, Dodge::Slim);
        assert_eq!((i.slim_w, i.slim_h), (120.0, 6.0));
        assert_eq!(parse("[island]
dodge = \"off\"").unwrap().island.dodge, Dodge::Off);
    }

    #[test]
    fn parse_accepts_utf8_bom_from_editors() {
        assert_eq!(parse("\u{FEFF}theme = \"black\"").unwrap().theme, "black");
    }

    #[test]
    fn unknown_theme_name_falls_back_to_glass() {
        let c = parse("theme=\"nope\"").unwrap();
        assert_eq!(c.active_theme().backdrop, Backdrop::Glass);
    }

    #[test]
    fn general_scale_defaults_to_100_accepts_80_to_150_in_steps_of_10_and_rejects_others() {
        assert_eq!(parse("").unwrap().general.scale, 100);
        for pct in (80..=150).step_by(10) {
            assert_eq!(parse(&format!("[general]\nscale = {pct}\n")).unwrap().general.scale, pct);
        }
        for bad in [0, 70, 75, 85, 105, 155, 160, -10] {
            assert!(parse(&format!("[general]\nscale = {bad}\n")).is_err(), "scale {bad} should be rejected");
        }
    }

    #[test]
    fn effective_scale_multiplies_monitor_scale_by_percentage() {
        assert!((effective_scale(1.0, 100) - 1.0).abs() < 1e-6);
        assert!((effective_scale(1.25, 80) - 1.0).abs() < 1e-6);
        assert!((effective_scale(1.25, 150) - 1.875).abs() < 1e-6);
        assert!((effective_scale(1.5, 120) - 1.8).abs() < 1e-6);
    }

    #[test]
    fn hotkeys_defaults_match_volume_lofi_snippets_and_remap() {
        use crate::window::hotkeys::Hotkey;
        let h = parse("").unwrap().hotkeys;
        assert_eq!(h.volume.len(), 4);
        assert_eq!(h.volume.get(&Hotkey::parse("f6").unwrap()), Some(&10));
        assert_eq!(h.volume.get(&Hotkey::parse("shift+f6").unwrap()), Some(&30));
        assert_eq!(h.volume.get(&Hotkey::parse("f7").unwrap()), Some(&60));
        assert_eq!(h.volume.get(&Hotkey::parse("shift+f7").unwrap()), Some(&80));
        assert_eq!(h.lofi, Hotkey::parse("shift+f1"));
        assert_eq!(h.listen, Hotkey::parse("shift+f2"));
        assert!(h.snippets.is_empty());
        assert_eq!(h.remap.len(), 2);
        assert_eq!(
            h.remap.get(&Hotkey::parse_remap_source("insert").unwrap()),
            Hotkey::parse("ctrl+w").as_ref()
        );
        assert_eq!(
            h.remap.get(&Hotkey::parse_remap_source("capslock").unwrap()),
            Hotkey::parse("win+space").as_ref()
        );
    }

    #[test]
    fn hotkeys_turn_off_when_empty() {
        let none = parse("[hotkeys]\nvolume = {}\nlofi = \"\"\nlisten = \"\"\nsnippets = {}\nremap = {}\n")
            .unwrap()
            .hotkeys;
        assert!(none.volume.is_empty());
        assert_eq!(none.lofi, None);
        assert_eq!(none.listen, None);
        assert!(none.snippets.is_empty());
        assert!(none.remap.is_empty());

        let lofi_off = parse("[hotkeys]\nlofi = \"off\"\n").unwrap().hotkeys;
        assert_eq!(lofi_off.volume.len(), 4, "volume keeps its defaults");
        assert_eq!(lofi_off.lofi, None);
        assert_eq!(lofi_off.listen, crate::window::hotkeys::Hotkey::parse("shift+f2"), "listen keeps its default");
        assert_eq!(lofi_off.remap.len(), 2, "remap keeps its defaults");

        let listen_off = parse("[hotkeys]\nlisten = \"off\"\n").unwrap().hotkeys;
        assert_eq!(listen_off.listen, None);
        assert_eq!(listen_off.lofi, crate::window::hotkeys::Hotkey::parse("shift+f1"), "lofi keeps its default");
    }

    #[test]
    fn hotkeys_parse_snippets_and_custom_remaps() {
        use crate::window::hotkeys::Hotkey;
        let h = parse(
            "[hotkeys]\nsnippets = { \"ctrl+win+0\" = \"example-zero\", \"ctrl+win+m\" = \"hello@example.test\" }\n",
        )
        .unwrap()
        .hotkeys;
        assert_eq!(
            h.snippets.get(&Hotkey::parse("ctrl+win+0").unwrap()).map(String::as_str),
            Some("example-zero")
        );
        assert_eq!(
            h.snippets.get(&Hotkey::parse("ctrl+win+m").unwrap()).map(String::as_str),
            Some("hello@example.test")
        );
        // Debug output must never leak snippet values.
        assert!(!format!("{h:?}").contains("example-zero"));
    }

    #[test]
    fn hotkeys_reject_out_of_range_levels_and_bad_keys() {
        // Boundary levels 0 and 100 are accepted.
        let ok = parse("[hotkeys]\nvolume = { f6 = 0, \"shift+f6\" = 100 }\n").unwrap().hotkeys;
        assert_eq!(ok.volume.len(), 2);

        for bad in [
            "[hotkeys]\nvolume = { f6 = -1 }\n",
            "[hotkeys]\nvolume = { f6 = 101 }\n",
            "[hotkeys]\nvolume = { \"notakey\" = 50 }\n",
            "[hotkeys]\nvolume = { \"a\" = 50 }\n",
            "[hotkeys]\nvolume = { \"shift+a\" = 50 }\n",
            "[hotkeys]\nvolume = { \"capslock\" = 50 }\n",
            "[hotkeys]\nvolume = { \"\" = 50 }\n",
            "[hotkeys]\nvolume = { f6 = 10, F6 = 20 }\n",
            "[hotkeys]\nlofi = \"notakey\"\n",
            "[hotkeys]\nlofi = \"a\"\n",
            "[hotkeys]\nlofi = \"shift+a\"\n",
            "[hotkeys]\nlofi = \"capslock\"\n",
            "[hotkeys]\nlisten = \"notakey\"\n",
            "[hotkeys]\nlisten = \"a\"\n",
            "[hotkeys]\nlisten = \"shift+a\"\n",
            "[hotkeys]\nlisten = \"capslock\"\n",
            "[hotkeys]\nsnippets = { \"a\" = \"sample\" }\n",
            "[hotkeys]\nsnippets = { \"shift+a\" = \"sample\" }\n",
            "[hotkeys]\nsnippets = { \"capslock\" = \"sample\" }\n",
            "[hotkeys]\nsnippets = { \"notakey\" = \"sample\" }\n",
            "[hotkeys]\nsnippets = { \"\" = \"sample\" }\n",
            "[hotkeys]\nsnippets = { \"ctrl+win+0\" = \"one\", \"Ctrl+Win+0\" = \"two\" }\n",
            "[hotkeys]\nremap = { \"a\" = \"ctrl+w\" }\n",
            "[hotkeys]\nremap = { \"notakey\" = \"ctrl+w\" }\n",
            "[hotkeys]\nremap = { insert = \"a\" }\n",
            "[hotkeys]\nremap = { insert = \"notakey\" }\n",
            "[hotkeys]\nremap = { insert = \"\" }\n",
            "[hotkeys]\nremap = { insert = \"off\" }\n",
            "[hotkeys]\nremap = { insert = \"ctrl+w\", INSERT = \"ctrl+t\" }\n",
            "[hotkeys]\nunknown = \"f8\"\n",
        ] {
            let err = parse(bad).unwrap_err();
            assert!(
                !err.message.contains("sample"),
                "error for {bad:?} must not include snippet text: {}",
                err.message
            );
        }
    }

    #[test]
    fn hotkeys_reject_keys_bound_twice_across_sections() {
        for dup in [
            // volume + lofi
            "[hotkeys]\nlofi = \"f6\"\n",
            // volume + listen
            "[hotkeys]\nlisten = \"f6\"\n",
            // lofi + listen
            "[hotkeys]\nlisten = \"shift+f1\"\n",
            // volume + snippets
            "[hotkeys]\nsnippets = { f6 = \"never-leak-this\" }\n",
            // lofi + snippets
            "[hotkeys]\nsnippets = { \"shift+f1\" = \"never-leak-this\" }\n",
            // listen + snippets
            "[hotkeys]\nsnippets = { \"shift+f2\" = \"never-leak-this\" }\n",
            // remap + snippets (insert is in default remap)
            "[hotkeys]\nsnippets = { insert = \"never-leak-this\" }\n",
            // volume + remap
            "[hotkeys]\nremap = { f6 = \"ctrl+w\" }\n",
            // lofi + remap
            "[hotkeys]\nremap = { \"shift+f1\" = \"ctrl+w\" }\n",
            // listen + remap
            "[hotkeys]\nremap = { \"shift+f2\" = \"ctrl+w\" }\n",
        ] {
            let err = parse(dup).unwrap_err();
            assert!(
                err.message.contains("duplicate hotkey"),
                "expected duplicate error for {dup:?}, got: {}",
                err.message
            );
            assert!(
                !err.message.contains("never-leak-this"),
                "duplicate error must not include snippet text: {}",
                err.message
            );
        }
    }
}
