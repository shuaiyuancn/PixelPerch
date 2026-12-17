//! Global hotkeys: fixed-level volume shortcuts, Lofi play/pause, Listen
//! on/off and key remaps, registered with Windows on the overlay window. Text
//! snippets are handled by `window/snippet_keys.rs` through a low-level
//! keyboard hook because Windows reserves most `Ctrl+Win` chords.

use std::fmt;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_CAPITAL, VK_F1, VK_INSERT, VK_OEM_3, VK_SNAPSHOT, VK_SPACE,
};

use crate::config::HotkeysCfg;

/// What a `RegisterHotKey`-registered global hotkey does when pressed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyAction {
    /// Set the default output's master volume to this percentage (0..=100).
    Volume(u8),
    /// Toggle Lofi playback.
    LofiToggle,
    /// Toggle Listen on or off.
    ListenToggle,
    /// Send `target` as a key chord after releasing `trigger`'s modifiers.
    Remap { trigger: Hotkey, target: Hotkey },
}

/// A global key combination: modifier flags and a Win32 virtual key code.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Hotkey {
    mods: u32,
    vk: u16,
}

const MODS: [(&str, HOT_KEY_MODIFIERS); 4] = [
    ("ctrl", MOD_CONTROL),
    ("alt", MOD_ALT),
    ("shift", MOD_SHIFT),
    ("win", MOD_WIN),
];

fn key_code(name: &str) -> Option<u16> {
    match name {
        "space" => return Some(VK_SPACE.0),
        "printscreen" => return Some(VK_SNAPSHOT.0),
        "insert" => return Some(VK_INSERT.0),
        "capslock" => return Some(VK_CAPITAL.0),
        "`" => return Some(VK_OEM_3.0),
        _ => {}
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        return (1..=24).contains(&n).then(|| VK_F1.0 + n - 1);
    }
    let one = name.as_bytes();
    (one.len() == 1 && one[0].is_ascii_alphanumeric())
        .then(|| u16::from(one[0].to_ascii_uppercase()))
}

fn key_name(vk: u16) -> String {
    match vk {
        k if k == VK_SPACE.0 => "Space".into(),
        k if k == VK_SNAPSHOT.0 => "Print Screen".into(),
        k if k == VK_INSERT.0 => "Insert".into(),
        k if k == VK_CAPITAL.0 => "Caps Lock".into(),
        k if k == VK_OEM_3.0 => "`".into(),
        k if (VK_F1.0..VK_F1.0 + 24).contains(&k) => format!("F{}", k - VK_F1.0 + 1),
        k => char::from(k as u8).to_string(),
    }
}

/// Typing keys (letters, digits, Space, backtick, Caps Lock) need Ctrl, Alt or
/// Win so they aren't stolen from normal typing. Function keys, Print Screen
/// and Insert are safe alone or with Shift.
fn needs_non_shift_modifier(vk: u16) -> bool {
    let is_fn = (VK_F1.0..VK_F1.0 + 24).contains(&vk);
    let is_special = vk == VK_SNAPSHOT.0 || vk == VK_INSERT.0;
    !(is_fn || is_special)
}

impl Hotkey {
    fn parse_inner(s: &str, allow_bare_capslock: bool) -> Option<Hotkey> {
        let s = s.trim().to_ascii_lowercase();
        if s.is_empty() || s == "off" {
            return None;
        }
        let mut parts: Vec<&str> = s.split('+').map(str::trim).collect();
        let vk = key_code(parts.pop()?)?;
        let mut mods = 0u32;
        for p in parts {
            mods |= MODS.iter().find(|(n, _)| *n == p)?.1.0;
        }
        let allowed_bare = allow_bare_capslock && vk == VK_CAPITAL.0;
        if !allowed_bare && needs_non_shift_modifier(vk) && (mods & !MOD_SHIFT.0 == 0) {
            return None;
        }
        Some(Hotkey { mods, vk })
    }

    /// Parses a key combination such as `"f6"`, `"shift+f1"` or `"ctrl+shift+x"`.
    /// Typing keys (and Caps Lock) alone or with Shift only are refused.
    pub fn parse(s: &str) -> Option<Hotkey> {
        Self::parse_inner(s, false)
    }

    /// Like [`Hotkey::parse`], but also accepts bare `capslock` as a remap
    /// source so it can be registered on its own without toggling Caps Lock.
    pub fn parse_remap_source(s: &str) -> Option<Hotkey> {
        Self::parse_inner(s, true)
    }

    /// Win32 `MOD_*` bitmask for this hotkey.
    pub fn mods(self) -> u32 {
        self.mods
    }

    /// Win32 virtual-key code for this hotkey.
    pub fn vk(self) -> u16 {
        self.vk
    }
}

/// `"Shift+F6"`, as people write it.
impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (name, m) in MODS {
            if self.mods & m.0 != 0 {
                write!(f, "{}{}+", name[..1].to_uppercase(), &name[1..])?;
            }
        }
        f.write_str(&key_name(self.vk))
    }
}

/// Maps a hotkey to the `RegisterHotKey` action configured for it, if any.
/// When the Lofi or Listen tab is switched off, its key maps to `None`.
/// Snippets are handled by the low-level keyboard hook (`snippet_keys`) and
/// return `None`.
pub fn action_for(
    cfg: &HotkeysCfg,
    key: Hotkey,
    lofi_enabled: bool,
    listen_enabled: bool,
) -> Option<HotkeyAction> {
    if let Some(&level) = cfg.volume.get(&key) {
        return Some(HotkeyAction::Volume(level));
    }
    if lofi_enabled && cfg.lofi == Some(key) {
        return Some(HotkeyAction::LofiToggle);
    }
    if listen_enabled && cfg.listen == Some(key) {
        return Some(HotkeyAction::ListenToggle);
    }
    if let Some(&target) = cfg.remap.get(&key) {
        return Some(HotkeyAction::Remap { trigger: key, target });
    }
    None
}

/// Active `RegisterHotKey` bindings for the current config (volume, Lofi,
/// Listen and remaps). Snippets are omitted because they use `snippet_keys`
/// instead.
pub fn bindings(
    cfg: &HotkeysCfg,
    lofi_enabled: bool,
    listen_enabled: bool,
) -> Vec<(Hotkey, HotkeyAction)> {
    let mut out: Vec<(Hotkey, HotkeyAction)> = cfg
        .volume
        .iter()
        .map(|(&key, &level)| (key, HotkeyAction::Volume(level)))
        .collect();
    if lofi_enabled
        && let Some(key) = cfg.lofi
        && !cfg.volume.contains_key(&key)
    {
        out.push((key, HotkeyAction::LofiToggle));
    }
    if listen_enabled
        && let Some(key) = cfg.listen
        && !cfg.volume.contains_key(&key)
        && (!lofi_enabled || cfg.lofi != Some(key))
    {
        out.push((key, HotkeyAction::ListenToggle));
    }
    for (&key, &target) in &cfg.remap {
        out.push((key, HotkeyAction::Remap { trigger: key, target }));
    }
    out
}

/// The hotkeys currently registered on the overlay window.
#[derive(Default)]
pub struct Hotkeys {
    registered: Vec<(i32, Hotkey, HotkeyAction)>,
}

impl Hotkeys {
    /// Syncs Windows' registered hotkeys to `want`. Already-registered keys
    /// stay registered; removed keys are unregistered; new keys that another
    /// app owns are returned in the refused list while the rest stay active.
    pub fn sync(&mut self, hwnd: HWND, want: &[(Hotkey, HotkeyAction)]) -> Vec<Hotkey> {
        self.registered.retain(|&(id, key, _)| {
            if want.iter().any(|(wk, _)| *wk == key) {
                true
            } else {
                unsafe {
                    let _ = UnregisterHotKey(Some(hwnd), id);
                }
                false
            }
        });

        let mut refused = Vec::new();
        for (key, action) in want {
            if let Some(entry) = self.registered.iter_mut().find(|(_, k, _)| *k == *key) {
                entry.2 = action.clone();
                continue;
            }
            let id = self.next_free_id();
            let ok = unsafe {
                RegisterHotKey(
                    Some(hwnd),
                    id,
                    HOT_KEY_MODIFIERS(key.mods) | MOD_NOREPEAT,
                    u32::from(key.vk),
                )
                .is_ok()
            };
            if ok {
                self.registered.push((id, *key, action.clone()));
            } else {
                refused.push(*key);
            }
        }
        refused
    }

    /// The action for a `WM_HOTKEY` wParam id.
    pub fn action_by_id(&self, id: usize) -> Option<HotkeyAction> {
        let id = i32::try_from(id).ok()?;
        self.registered.iter().find(|(rid, _, _)| *rid == id).map(|(_, _, act)| act.clone())
    }

    fn next_free_id(&self) -> i32 {
        (1..=0xBFFF)
            .find(|&id| !self.registered.iter().any(|(rid, _, _)| *rid == id))
            .unwrap_or(1)
    }
}

/// Keys another program had, and how often they were asked for.
#[derive(Default)]
pub struct Refused(Vec<(Hotkey, u32)>);

impl Refused {
    /// True if `key` has not been refused in the previous round.
    pub fn is_new(&self, key: &Hotkey) -> bool {
        !self.0.iter().any(|(o, _)| o == key)
    }

    /// The keys refused this time. Gives those to tell the user about: the
    /// second time only, as a copy of ours may just be closing.
    pub fn note(&mut self, now: &[Hotkey]) -> Vec<Hotkey> {
        let times = |k: &Hotkey| self.0.iter().find(|(o, _)| o == k).map_or(1, |(_, n)| n + 1);
        self.0 = now.iter().map(|k| (*k, times(k))).collect();
        self.0.iter().filter(|(_, n)| *n == 2).map(|(k, _)| *k).collect()
    }

    /// When to ask again (ms).
    pub fn wait(&self) -> Option<u32> {
        let least = self.0.iter().map(|(_, n)| *n).min()?;
        Some(if least == 1 { 3_000 } else { 30_000 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_key_is_asked_for_again_and_told_once() {
        let key = Hotkey::parse("f6").unwrap();
        let mut r = Refused::default();
        assert!(r.is_new(&key));
        assert!(r.note(&[key]).is_empty() && r.wait() == Some(3_000));
        assert!(!r.is_new(&key));
        assert_eq!(r.note(&[key]), [key]);
        assert!(r.note(&[key]).is_empty() && r.wait() == Some(30_000));
        assert!(r.note(&[]).is_empty() && r.wait().is_none());
    }

    #[test]
    fn keys_are_read_as_people_write_them() {
        assert_eq!(Hotkey::parse("f6").unwrap().to_string(), "F6");
        assert_eq!(Hotkey::parse("shift+f6").unwrap().to_string(), "Shift+F6");
        assert_eq!(Hotkey::parse("f7").unwrap().to_string(), "F7");
        assert_eq!(Hotkey::parse("shift+f7").unwrap().to_string(), "Shift+F7");
        assert_eq!(Hotkey::parse("shift+f1").unwrap().to_string(), "Shift+F1");
        assert_eq!(Hotkey::parse("shift+f2").unwrap().to_string(), "Shift+F2");
        assert_eq!(Hotkey::parse("alt+space").unwrap().to_string(), "Alt+Space");
        assert_eq!(Hotkey::parse(" Ctrl + Shift + x ").unwrap().to_string(), "Ctrl+Shift+X");
        assert_eq!(Hotkey::parse("ctrl+printscreen").unwrap().to_string(), "Ctrl+Print Screen");
        assert_eq!(Hotkey::parse("win+f12").unwrap().to_string(), "Win+F12");
    }

    #[test]
    fn keys_needed_for_typing_and_bad_names_are_refused() {
        for s in [
            "",
            "off",
            "a",
            "1",
            "space",
            "`",
            "capslock",
            "shift+capslock",
            "shift+a",
            "shift+space",
            "ctrl+",
            "ctrl+nonsense",
            "foo+a",
            "f0",
            "f25",
            "alt+f25",
        ] {
            assert_eq!(Hotkey::parse(s), None, "{s:?}");
        }
    }

    #[test]
    fn remap_source_accepts_insert_and_capslock_alone_but_refuses_typing_keys() {
        assert_eq!(Hotkey::parse_remap_source("insert").unwrap().to_string(), "Insert");
        assert_eq!(Hotkey::parse_remap_source("capslock").unwrap().to_string(), "Caps Lock");
        assert_eq!(Hotkey::parse_remap_source("a"), None);
        assert_eq!(Hotkey::parse_remap_source("space"), None);
    }

    #[test]
    fn action_for_maps_volume_lofi_listen_and_remaps_and_skips_snippets() {
        let mut cfg = HotkeysCfg::default();
        let snip = Hotkey::parse("ctrl+win+0").unwrap();
        cfg.snippets.insert(snip, "example".into());

        let f6 = Hotkey::parse("f6").unwrap();
        let sf6 = Hotkey::parse("shift+f6").unwrap();
        let f7 = Hotkey::parse("f7").unwrap();
        let sf7 = Hotkey::parse("shift+f7").unwrap();
        let sf1 = Hotkey::parse("shift+f1").unwrap();
        let sf2 = Hotkey::parse("shift+f2").unwrap();
        let ins = Hotkey::parse_remap_source("insert").unwrap();
        let caps = Hotkey::parse_remap_source("capslock").unwrap();
        let f8 = Hotkey::parse("f8").unwrap();

        assert_eq!(action_for(&cfg, f6, true, true), Some(HotkeyAction::Volume(10)));
        assert_eq!(action_for(&cfg, sf6, true, true), Some(HotkeyAction::Volume(30)));
        assert_eq!(action_for(&cfg, f7, true, true), Some(HotkeyAction::Volume(60)));
        assert_eq!(action_for(&cfg, sf7, true, true), Some(HotkeyAction::Volume(80)));
        assert_eq!(action_for(&cfg, sf1, true, true), Some(HotkeyAction::LofiToggle));
        assert_eq!(action_for(&cfg, sf1, false, true), None, "Lofi off: key does nothing");
        assert_eq!(action_for(&cfg, sf2, true, true), Some(HotkeyAction::ListenToggle));
        assert_eq!(action_for(&cfg, sf2, true, false), None, "Listen off: key does nothing");
        assert_eq!(
            action_for(&cfg, snip, true, true),
            None,
            "snippets use the keyboard hook, not RegisterHotKey"
        );
        assert_eq!(
            action_for(&cfg, ins, true, true),
            Some(HotkeyAction::Remap { trigger: ins, target: Hotkey::parse("ctrl+w").unwrap() })
        );
        assert_eq!(
            action_for(&cfg, caps, true, true),
            Some(HotkeyAction::Remap { trigger: caps, target: Hotkey::parse("win+space").unwrap() })
        );
        assert_eq!(action_for(&cfg, f8, true, true), None, "unbound key");
    }

    #[test]
    fn bindings_omits_lofi_and_listen_when_tabs_are_off_and_excludes_snippets() {
        let mut cfg = HotkeysCfg::default();
        let snip = Hotkey::parse("ctrl+win+0").unwrap();
        cfg.snippets.insert(snip, "example".into());

        let both = bindings(&cfg, true, true);
        let no_lofi = bindings(&cfg, false, true);
        let no_listen = bindings(&cfg, true, false);
        let neither = bindings(&cfg, false, false);
        assert_eq!(both.len(), 8);
        assert_eq!(no_lofi.len(), 7);
        assert_eq!(no_listen.len(), 7);
        assert_eq!(neither.len(), 6);
        assert!(both.iter().any(|(_, a)| *a == HotkeyAction::LofiToggle));
        assert!(both.iter().any(|(_, a)| *a == HotkeyAction::ListenToggle));
        assert!(!no_lofi.iter().any(|(_, a)| *a == HotkeyAction::LofiToggle));
        assert!(no_lofi.iter().any(|(_, a)| *a == HotkeyAction::ListenToggle));
        assert!(no_listen.iter().any(|(_, a)| *a == HotkeyAction::LofiToggle));
        assert!(!no_listen.iter().any(|(_, a)| *a == HotkeyAction::ListenToggle));
        assert!(!neither.iter().any(|(_, a)| *a == HotkeyAction::LofiToggle));
        assert!(!neither.iter().any(|(_, a)| *a == HotkeyAction::ListenToggle));
        assert!(!both.iter().any(|(k, _)| *k == snip));
    }
}
