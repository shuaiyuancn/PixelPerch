//! Builds and sends Win32 `SendInput` keyboard sequences for text snippets and
//! key remaps.
//!
//! Sequence construction is pure and unit-tested; only [`send`] calls Win32.

use std::mem::size_of;

use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, SendInput, VIRTUAL_KEY,
    VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
};

use crate::window::hotkeys::Hotkey;

/// Unassigned virtual key pressed while Win (or Alt) is down so releasing it
/// does not open the Start menu or activate a window's menu bar.
pub const VK_MASK: u16 = 0xE8;

fn key_event(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                ..Default::default()
            },
        },
    }
}

fn unicode_event(unit: u16, up: bool) -> INPUT {
    let flags = if up { KEYEVENTF_UNICODE | KEYEVENTF_KEYUP } else { KEYEVENTF_UNICODE };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: unit, dwFlags: flags, ..Default::default() },
        },
    }
}

/// Releases any modifier keys held for `trigger`. When Win or Alt is among
/// them, emits [`VK_MASK`] first so their key-ups don't open Start or a menu.
fn push_release_modifiers(out: &mut Vec<INPUT>, mods: u32) {
    if mods == 0 {
        return;
    }
    if mods & (MOD_WIN.0 | MOD_ALT.0) != 0 {
        out.push(key_event(VK_MASK, false));
        out.push(key_event(VK_MASK, true));
    }
    if mods & MOD_CONTROL.0 != 0 {
        out.push(key_event(VK_LCONTROL.0, true));
        out.push(key_event(VK_RCONTROL.0, true));
    }
    if mods & MOD_ALT.0 != 0 {
        out.push(key_event(VK_LMENU.0, true));
        out.push(key_event(VK_RMENU.0, true));
    }
    if mods & MOD_SHIFT.0 != 0 {
        out.push(key_event(VK_LSHIFT.0, true));
        out.push(key_event(VK_RSHIFT.0, true));
    }
    if mods & MOD_WIN.0 != 0 {
        out.push(key_event(VK_LWIN.0, true));
        out.push(key_event(VK_RWIN.0, true));
    }
}

/// Builds the `SendInput` sequence that types `text` after `trigger` fires.
///
/// The user's fingers are still on `trigger`'s modifiers, so they are released
/// first (masking Win/Alt with [`VK_MASK`] before their key-ups) and never
/// pressed again. `text` is encoded as UTF-16 `KEYEVENTF_UNICODE` events so
/// keyboard layouts don't alter it and non-BMP characters become surrogate pairs.
pub fn snippet_inputs(trigger: Hotkey, text: &str) -> Vec<INPUT> {
    let mut out = Vec::with_capacity(10 + text.len() * 2);
    push_release_modifiers(&mut out, trigger.mods());
    for unit in text.encode_utf16() {
        out.push(unicode_event(unit, false));
        out.push(unicode_event(unit, true));
    }
    out
}

/// Builds the `SendInput` sequence that sends `target` after `trigger` fires.
///
/// Any modifiers on `trigger` are released first. Then `target`'s modifiers go
/// down, its key goes down and up, [`VK_MASK`] is tapped if `target` holds Win
/// (so Win+Space never opens Start), and `target`'s modifiers come up in reverse.
pub fn remap_inputs(trigger: Hotkey, target: Hotkey) -> Vec<INPUT> {
    let mut out = Vec::with_capacity(16);
    push_release_modifiers(&mut out, trigger.mods());

    let mods = target.mods();
    let mod_vks: [u16; 4] = [VK_LCONTROL.0, VK_LMENU.0, VK_LSHIFT.0, VK_LWIN.0];
    let mod_flags: [u32; 4] = [MOD_CONTROL.0, MOD_ALT.0, MOD_SHIFT.0, MOD_WIN.0];

    for (vk, flag) in mod_vks.into_iter().zip(mod_flags) {
        if mods & flag != 0 {
            out.push(key_event(vk, false));
        }
    }

    out.push(key_event(target.vk(), false));
    out.push(key_event(target.vk(), true));

    if mods & MOD_WIN.0 != 0 {
        out.push(key_event(VK_MASK, false));
        out.push(key_event(VK_MASK, true));
    }

    for (vk, flag) in mod_vks.into_iter().zip(mod_flags).rev() {
        if mods & flag != 0 {
            out.push(key_event(vk, true));
        }
    }

    out
}

/// Sends a pre-built keyboard sequence through Win32 `SendInput`.
pub fn send(inputs: &[INPUT]) {
    if inputs.is_empty() {
        return;
    }
    unsafe {
        SendInput(inputs, size_of::<INPUT>() as i32);
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_SPACE;

    use super::*;

    /// Compact representation of an `INPUT` for readable assertions.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Ev {
        VkDown(u16),
        VkUp(u16),
        UniDown(u16),
        UniUp(u16),
    }

    fn decode(inputs: &[INPUT]) -> Vec<Ev> {
        inputs
            .iter()
            .map(|inp| {
                assert_eq!(inp.r#type, INPUT_KEYBOARD);
                let ki = unsafe { inp.Anonymous.ki };
                let up = ki.dwFlags.0 & KEYEVENTF_KEYUP.0 != 0;
                let uni = ki.dwFlags.0 & KEYEVENTF_UNICODE.0 != 0;
                if uni {
                    assert_eq!(ki.wVk.0, 0);
                    if up { Ev::UniUp(ki.wScan) } else { Ev::UniDown(ki.wScan) }
                } else {
                    assert_eq!(ki.wScan, 0);
                    if up { Ev::VkUp(ki.wVk.0) } else { Ev::VkDown(ki.wVk.0) }
                }
            })
            .collect()
    }

    #[test]
    fn ctrl_win_snippet_masks_win_and_releases_modifiers_before_typing() {
        let trigger = Hotkey::parse("ctrl+win+0").unwrap();
        let evs = decode(&snippet_inputs(trigger, "ab"));
        assert_eq!(
            evs,
            vec![
                Ev::VkDown(VK_MASK),
                Ev::VkUp(VK_MASK),
                Ev::VkUp(VK_LCONTROL.0),
                Ev::VkUp(VK_RCONTROL.0),
                Ev::VkUp(VK_LWIN.0),
                Ev::VkUp(VK_RWIN.0),
                Ev::UniDown(u16::from(b'a')),
                Ev::UniUp(u16::from(b'a')),
                Ev::UniDown(u16::from(b'b')),
                Ev::UniUp(u16::from(b'b')),
            ]
        );
    }

    #[test]
    fn snippet_never_re_presses_modifiers_after_typing() {
        let trigger = Hotkey::parse("ctrl+alt+shift+win+m").unwrap();
        let evs = decode(&snippet_inputs(trigger, "x"));
        let first_uni = evs.iter().position(|e| matches!(e, Ev::UniDown(_))).unwrap();
        assert!(evs[first_uni..].iter().all(|e| matches!(e, Ev::UniDown(_) | Ev::UniUp(_))));
    }

    #[test]
    fn snippet_without_win_or_alt_skips_mask() {
        let trigger = Hotkey::parse("ctrl+shift+k").unwrap();
        let evs = decode(&snippet_inputs(trigger, "z"));
        assert_eq!(
            evs,
            vec![
                Ev::VkUp(VK_LCONTROL.0),
                Ev::VkUp(VK_RCONTROL.0),
                Ev::VkUp(VK_LSHIFT.0),
                Ev::VkUp(VK_RSHIFT.0),
                Ev::UniDown(u16::from(b'z')),
                Ev::UniUp(u16::from(b'z')),
            ]
        );
    }

    #[test]
    fn snippet_encodes_non_bmp_characters_as_utf16_surrogate_pairs() {
        let trigger = Hotkey::parse("f8").unwrap();
        // U+1F600 (😀) -> 0xD83D, 0xDE00; U+4E2D (中) -> 0x4E2D.
        let evs = decode(&snippet_inputs(trigger, "😀中"));
        assert_eq!(
            evs,
            vec![
                Ev::UniDown(0xD83D),
                Ev::UniUp(0xD83D),
                Ev::UniDown(0xDE00),
                Ev::UniUp(0xDE00),
                Ev::UniDown(0x4E2D),
                Ev::UniUp(0x4E2D),
            ]
        );
    }

    #[test]
    fn insert_remaps_to_ctrl_w_in_chord_order() {
        let trigger = Hotkey::parse_remap_source("insert").unwrap();
        let target = Hotkey::parse("ctrl+w").unwrap();
        assert_eq!(
            decode(&remap_inputs(trigger, target)),
            vec![
                Ev::VkDown(VK_LCONTROL.0),
                Ev::VkDown(u16::from(b'W')),
                Ev::VkUp(u16::from(b'W')),
                Ev::VkUp(VK_LCONTROL.0),
            ]
        );
    }

    #[test]
    fn capslock_remaps_to_win_space_with_win_mask_before_release() {
        let trigger = Hotkey::parse_remap_source("capslock").unwrap();
        let target = Hotkey::parse("win+space").unwrap();
        assert_eq!(
            decode(&remap_inputs(trigger, target)),
            vec![
                Ev::VkDown(VK_LWIN.0),
                Ev::VkDown(VK_SPACE.0),
                Ev::VkUp(VK_SPACE.0),
                Ev::VkDown(VK_MASK),
                Ev::VkUp(VK_MASK),
                Ev::VkUp(VK_LWIN.0),
            ]
        );
    }

    #[test]
    fn multi_modifier_remap_releases_modifiers_in_reverse_order() {
        let trigger = Hotkey::parse_remap_source("insert").unwrap();
        let target = Hotkey::parse("ctrl+shift+t").unwrap();
        assert_eq!(
            decode(&remap_inputs(trigger, target)),
            vec![
                Ev::VkDown(VK_LCONTROL.0),
                Ev::VkDown(VK_LSHIFT.0),
                Ev::VkDown(u16::from(b'T')),
                Ev::VkUp(u16::from(b'T')),
                Ev::VkUp(VK_LSHIFT.0),
                Ev::VkUp(VK_LCONTROL.0),
            ]
        );
    }

    #[test]
    fn remap_from_modified_trigger_releases_trigger_mods_first() {
        let trigger = Hotkey::parse_remap_source("ctrl+win+f9").unwrap();
        let target = Hotkey::parse("ctrl+w").unwrap();
        assert_eq!(
            decode(&remap_inputs(trigger, target)),
            vec![
                Ev::VkDown(VK_MASK),
                Ev::VkUp(VK_MASK),
                Ev::VkUp(VK_LCONTROL.0),
                Ev::VkUp(VK_RCONTROL.0),
                Ev::VkUp(VK_LWIN.0),
                Ev::VkUp(VK_RWIN.0),
                Ev::VkDown(VK_LCONTROL.0),
                Ev::VkDown(u16::from(b'W')),
                Ev::VkUp(u16::from(b'W')),
                Ev::VkUp(VK_LCONTROL.0),
            ]
        );
    }
}
