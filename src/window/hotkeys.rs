//! Global hotkeys: fixed-level volume shortcuts, Lofi play/pause, text
//! snippets and key remaps, registered with Windows on the overlay window.

use std::fmt;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_CAPITAL, VK_F1, VK_INSERT, VK_OEM_3, VK_SNAPSHOT, VK_SPACE,
};

use crate::config::HotkeysCfg;

/// What a registered global hotkey does when pressed.
#[derive(Clone, PartialEq, Eq)]
pub enum HotkeyAction {
    /// Set the default output's master volume to this percentage (0..=100).
    Volume(u8),
    /// Toggle Lofi playback.
    LofiToggle,
    /// Type a text snippet into the active window after releasing `trigger`'s modifiers.
    Snippet { trigger: Hotkey, text: String },
    /// Send `target` as a key chord after releasing `trigger`'s modifiers.
    Remap { trigger: Hotkey, target: Hotkey },
}

impl fmt::Debug for HotkeyAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HotkeyAction::Volume(v) => f.debug_tuple("Volume").field(v).finish(),
            HotkeyAction::LofiToggle => f.write_str("LofiToggle"),
            // Never print snippet text in debug output.
            HotkeyAction::Snippet { trigger, .. } => {
                f.debug_struct("Snippet").field("trigger", trigger).field("text", &"<redacted>").finish()
            }
            HotkeyAction::Remap { trigger, target } => {
                f.debug_struct("Remap").field("trigger", trigger).field("target", target).finish()
            }
        }
    }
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

/// Maps a hotkey to the action configured for it, if any.
/// When the Lofi tab is switched off, the Lofi key maps to `None`.
pub fn action_for(cfg: &HotkeysCfg, key: Hotkey, lofi_enabled: bool) -> Option<HotkeyAction> {
    if let Some(&level) = cfg.volume.get(&key) {
        return Some(HotkeyAction::Volume(level));
    }
    if lofi_enabled && cfg.lofi == Some(key) {
        return Some(HotkeyAction::LofiToggle);
    }
    if let Some(text) = cfg.snippets.get(&key) {
        return Some(HotkeyAction::Snippet { trigger: key, text: text.clone() });
    }
    if let Some(&target) = cfg.remap.get(&key) {
        return Some(HotkeyAction::Remap { trigger: key, target });
    }
    None
}

/// Active global hotkey bindings for the current config.
pub fn bindings(cfg: &HotkeysCfg, lofi_enabled: bool) -> Vec<(Hotkey, HotkeyAction)> {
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
    for (&key, text) in &cfg.snippets {
        out.push((key, HotkeyAction::Snippet { trigger: key, text: text.clone() }));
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
    fn action_for_maps_volume_lofi_snippets_and_remaps() {
        let mut cfg = HotkeysCfg::default();
        let snip = Hotkey::parse("ctrl+win+0").unwrap();
        cfg.snippets.insert(snip, "example".into());

        let f6 = Hotkey::parse("f6").unwrap();
        let sf6 = Hotkey::parse("shift+f6").unwrap();
        let f7 = Hotkey::parse("f7").unwrap();
        let sf7 = Hotkey::parse("shift+f7").unwrap();
        let sf1 = Hotkey::parse("shift+f1").unwrap();
        let ins = Hotkey::parse_remap_source("insert").unwrap();
        let caps = Hotkey::parse_remap_source("capslock").unwrap();
        let f8 = Hotkey::parse("f8").unwrap();

        assert_eq!(action_for(&cfg, f6, true), Some(HotkeyAction::Volume(10)));
        assert_eq!(action_for(&cfg, sf6, true), Some(HotkeyAction::Volume(30)));
        assert_eq!(action_for(&cfg, f7, true), Some(HotkeyAction::Volume(60)));
        assert_eq!(action_for(&cfg, sf7, true), Some(HotkeyAction::Volume(80)));
        assert_eq!(action_for(&cfg, sf1, true), Some(HotkeyAction::LofiToggle));
        assert_eq!(action_for(&cfg, sf1, false), None, "Lofi off: key does nothing");
        assert_eq!(
            action_for(&cfg, snip, true),
            Some(HotkeyAction::Snippet { trigger: snip, text: "example".into() })
        );
        assert_eq!(
            action_for(&cfg, ins, true),
            Some(HotkeyAction::Remap { trigger: ins, target: Hotkey::parse("ctrl+w").unwrap() })
        );
        assert_eq!(
            action_for(&cfg, caps, true),
            Some(HotkeyAction::Remap { trigger: caps, target: Hotkey::parse("win+space").unwrap() })
        );
        assert_eq!(action_for(&cfg, f8, true), None, "unbound key");
    }

    #[test]
    fn bindings_omits_lofi_when_tab_is_off() {
        let cfg = HotkeysCfg::default();
        let on = bindings(&cfg, true);
        let off = bindings(&cfg, false);
        assert_eq!(on.len(), 7);
        assert_eq!(off.len(), 6);
        assert!(on.iter().any(|(_, a)| *a == HotkeyAction::LofiToggle));
        assert!(!off.iter().any(|(_, a)| *a == HotkeyAction::LofiToggle));
    }

    #[test]
    fn snippet_debug_redacts_text() {
        let act = HotkeyAction::Snippet {
            trigger: Hotkey::parse("ctrl+win+0").unwrap(),
            text: "not-for-logs".into(),
        };
        let dbg = format!("{act:?}");
        assert!(!dbg.contains("not-for-logs"), "debug output must never contain snippet text");
    }
}
