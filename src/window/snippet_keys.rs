//! Low-level keyboard hook for text snippet hotkeys.
//!
//! Windows reserves most `Ctrl+Win` combinations, so `RegisterHotKey` refuses
//! them with error 1409. A `WH_KEYBOARD_LL` hook on its own thread catches
//! configured snippet chords first, swallows the key down and its key up, and
//! posts the snippet index to the UI thread (`WM_APP_SNIPPET`), which types
//! the text through `sendkeys::snippet_inputs`.
//!
//! The hook callback reads only thread-local state owned by the hook thread,
//! so it never allocates, blocks on a lock or performs I/O. Config reloads
//! send a fresh chord list over a channel and wake the hook thread's message
//! loop with `WM_RELOAD_CHORDS`, which swaps the list outside the callback.

use std::cell::RefCell;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, VIRTUAL_KEY, VK_LCONTROL, VK_LMENU,
    VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_UP, MSG,
    PM_NOREMOVE, PeekMessageW, PostMessageW, PostThreadMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_APP, WM_QUIT,
};

use crate::events::WM_APP_SNIPPET;
use crate::window::hotkeys::Hotkey;

/// Thread message telling the hook thread to pull the latest chord list.
const WM_RELOAD_CHORDS: u32 = WM_APP + 1;

/// Physical modifier keys currently held down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModState {
    pub lctrl: bool,
    pub rctrl: bool,
    pub lalt: bool,
    pub ralt: bool,
    pub lshift: bool,
    pub rshift: bool,
    pub lwin: bool,
    pub rwin: bool,
}

impl ModState {
    /// Converts held physical modifier keys into a Win32 `MOD_*` bitmask.
    pub fn as_mod_bits(self) -> u32 {
        let mut bits = 0u32;
        if self.lctrl || self.rctrl {
            bits |= MOD_CONTROL.0;
        }
        if self.lalt || self.ralt {
            bits |= MOD_ALT.0;
        }
        if self.lshift || self.rshift {
            bits |= MOD_SHIFT.0;
        }
        if self.lwin || self.rwin {
            bits |= MOD_WIN.0;
        }
        bits
    }
}

/// What the hook should do with a low-level keyboard event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Forward the event to the next hook untouched.
    Pass,
    /// Swallow the event (a held repeat or the key up after a swallowed key down).
    Swallow,
    /// Swallow the event and fire the snippet at this index.
    Fire(usize),
}

/// Decides whether a key event matches a configured snippet chord.
///
/// Injected events (`LLKHF_INJECTED`) are always passed through untouched so
/// our own `SendInput` never retriggers. A matching key down records its
/// virtual key in `swallowed_vk` so auto-repeats and the matching key up are
/// swallowed too.
pub fn decide(
    chords: &[Hotkey],
    swallowed_vk: &mut Option<u32>,
    vk: u32,
    is_up: bool,
    injected: bool,
    mods: ModState,
) -> Decision {
    if injected {
        return Decision::Pass;
    }
    if is_up {
        if *swallowed_vk == Some(vk) {
            *swallowed_vk = None;
            return Decision::Swallow;
        }
        return Decision::Pass;
    }
    if *swallowed_vk == Some(vk) {
        return Decision::Swallow;
    }
    let mod_bits = mods.as_mod_bits();
    if let Some(index) = chords.iter().position(|c| u32::from(c.vk()) == vk && c.mods() == mod_bits) {
        *swallowed_vk = Some(vk);
        return Decision::Fire(index);
    }
    Decision::Pass
}

#[derive(Default)]
struct HookState {
    target: isize,
    chords: Vec<Hotkey>,
    swallowed_vk: Option<u32>,
}

thread_local! {
    /// Owned exclusively by the snippet hook thread; mutated only in its
    /// message loop outside `hook_proc` and borrowed only inside `hook_proc`.
    static STATE: RefCell<HookState> = RefCell::new(HookState::default());
}

/// The snippet hook and its dedicated thread; dropping it removes both.
pub struct SnippetKeys {
    thread_id: u32,
    handle: Option<JoinHandle<()>>,
    tx: Sender<Vec<Hotkey>>,
}

impl SnippetKeys {
    /// Starts the snippet hook thread watching for `chords` and posting
    /// `WM_APP_SNIPPET` to `target`.
    pub fn start(target: HWND, chords: Vec<Hotkey>) -> Result<SnippetKeys, String> {
        let target_raw = target.0 as isize;
        let (tx, rx) = channel();
        let (ready_tx, ready_rx) = channel();
        let handle = std::thread::Builder::new()
            .name("snippet-keys".into())
            .spawn(move || run(target_raw, chords, rx, &ready_tx))
            .map_err(|e| format!("snippet keys thread: {e}"))?;
        match ready_rx.recv() {
            Ok(Ok(thread_id)) => Ok(SnippetKeys { thread_id, handle: Some(handle), tx }),
            Ok(Err(e)) => {
                let _ = handle.join();
                Err(e)
            }
            Err(_) => Err("snippet keys thread ended early".into()),
        }
    }

    /// Replaces the active chord list on the hook thread without blocking `hook_proc`.
    pub fn update(&self, chords: Vec<Hotkey>) {
        if self.tx.send(chords).is_ok() {
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_RELOAD_CHORDS, WPARAM(0), LPARAM(0));
            }
        }
    }
}

impl Drop for SnippetKeys {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn run(
    target: isize,
    initial: Vec<Hotkey>,
    rx: Receiver<Vec<Hotkey>>,
    ready: &Sender<Result<u32, String>>,
) {
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.target = target;
        st.chords = initial;
        st.swallowed_vk = None;
    });

    let mut msg = MSG::default();
    let id = unsafe {
        // Give the thread its message queue before anyone posts to it.
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        GetCurrentThreadId()
    };
    let hook = unsafe {
        GetModuleHandleW(None)
            .and_then(|m| SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), Some(m.into()), 0))
    };
    let hook = match hook {
        Ok(h) => h,
        Err(e) => {
            let _ = ready.send(Err(format!("snippet keys hook: {e}")));
            return;
        }
    };
    let _ = ready.send(Ok(id));
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        if msg.message == WM_RELOAD_CHORDS
            && let Some(latest) = rx.try_iter().last()
        {
            STATE.with(|s| s.borrow_mut().chords = latest);
        }
    }
    unsafe {
        let _ = UnhookWindowsHookEx(hook);
    }
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.target = 0;
        st.chords.clear();
        st.swallowed_vk = None;
    });
}

fn down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(i32::from(vk.0)) < 0 }
}

fn read_mods() -> ModState {
    ModState {
        lctrl: down(VK_LCONTROL),
        rctrl: down(VK_RCONTROL),
        lalt: down(VK_LMENU),
        ralt: down(VK_RMENU),
        lshift: down(VK_LSHIFT),
        rshift: down(VK_RSHIFT),
        lwin: down(VK_LWIN),
        rwin: down(VK_RWIN),
    }
}

/// Runs for every key on the system: returns immediately with no allocation,
/// blocking lock or I/O.
unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lParam points to the key's KBDLLHOOKSTRUCT.
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let injected = k.flags.0 & LLKHF_INJECTED.0 != 0;
        if !injected {
            let is_up = k.flags.0 & LLKHF_UP.0 != 0;
            let (decision, target) = STATE.with(|s| {
                let st = &mut *s.borrow_mut();
                let need_mods = !is_up
                    && st.swallowed_vk != Some(k.vkCode)
                    && st.chords.iter().any(|c| u32::from(c.vk()) == k.vkCode);
                let mods = if need_mods { read_mods() } else { ModState::default() };
                let d = decide(&st.chords, &mut st.swallowed_vk, k.vkCode, is_up, false, mods);
                (d, st.target)
            });
            match decision {
                Decision::Pass => {}
                Decision::Swallow => return LRESULT(1),
                Decision::Fire(index) => {
                    let hwnd = HWND(target as *mut _);
                    unsafe {
                        let _ = PostMessageW(Some(hwnd), WM_APP_SNIPPET, WPARAM(index), LPARAM(0));
                    }
                    return LRESULT(1);
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chords(names: &[&str]) -> Vec<Hotkey> {
        names.iter().map(|s| Hotkey::parse(s).unwrap()).collect()
    }

    #[test]
    fn exact_chord_matches_and_returns_snippet_index() {
        let list = chords(&["ctrl+win+0", "ctrl+win+m"]);
        let mut swallowed = None;
        let ctrl_win = ModState { lctrl: true, lwin: true, ..ModState::default() };

        assert_eq!(decide(&list, &mut swallowed, u32::from(b'0'), false, false, ctrl_win), Decision::Fire(0));
        assert_eq!(swallowed, Some(u32::from(b'0')));

        swallowed = None;
        assert_eq!(decide(&list, &mut swallowed, u32::from(b'M'), false, false, ctrl_win), Decision::Fire(1));
        assert_eq!(swallowed, Some(u32::from(b'M')));

        // Unbound key passes through.
        swallowed = None;
        assert_eq!(decide(&list, &mut swallowed, u32::from(b'X'), false, false, ctrl_win), Decision::Pass);
    }

    #[test]
    fn extra_or_missing_modifiers_do_not_match() {
        let list = chords(&["ctrl+win+0"]);
        let mut swallowed = None;

        // Extra Shift or Alt does not match Ctrl+Win+0.
        let with_shift = ModState { lctrl: true, lwin: true, lshift: true, ..ModState::default() };
        let with_alt = ModState { lctrl: true, lwin: true, lalt: true, ..ModState::default() };
        assert_eq!(decide(&list, &mut swallowed, u32::from(b'0'), false, false, with_shift), Decision::Pass);
        assert_eq!(decide(&list, &mut swallowed, u32::from(b'0'), false, false, with_alt), Decision::Pass);

        // Missing Win or Ctrl does not match either.
        let only_ctrl = ModState { lctrl: true, ..ModState::default() };
        let only_win = ModState { lwin: true, ..ModState::default() };
        assert_eq!(decide(&list, &mut swallowed, u32::from(b'0'), false, false, only_ctrl), Decision::Pass);
        assert_eq!(decide(&list, &mut swallowed, u32::from(b'0'), false, false, only_win), Decision::Pass);
        assert_eq!(decide(&list, &mut swallowed, u32::from(b'0'), false, false, ModState::default()), Decision::Pass);
        assert_eq!(swallowed, None);
    }

    #[test]
    fn left_and_right_ctrl_and_win_both_count() {
        let list = chords(&["ctrl+win+s"]);
        let combos = [
            ModState { lctrl: true, lwin: true, ..ModState::default() },
            ModState { rctrl: true, lwin: true, ..ModState::default() },
            ModState { lctrl: true, rwin: true, ..ModState::default() },
            ModState { rctrl: true, rwin: true, ..ModState::default() },
            ModState { lctrl: true, rctrl: true, lwin: true, rwin: true, ..ModState::default() },
        ];
        for mods in combos {
            let mut swallowed = None;
            assert_eq!(decide(&list, &mut swallowed, u32::from(b'S'), false, false, mods), Decision::Fire(0));
        }

        // Right Alt and right Shift also count for chords that require them.
        let alt_shift = chords(&["alt+shift+f8"]);
        let mut swallowed = None;
        let mods = ModState { ralt: true, rshift: true, ..ModState::default() };
        assert_eq!(decide(&alt_shift, &mut swallowed, u32::from(alt_shift[0].vk()), false, false, mods), Decision::Fire(0));
    }

    #[test]
    fn injected_events_are_ignored() {
        let list = chords(&["ctrl+win+0"]);
        let mut swallowed = None;
        let ctrl_win = ModState { lctrl: true, lwin: true, ..ModState::default() };

        // Injected matching key down must not fire or mark swallowed.
        assert_eq!(decide(&list, &mut swallowed, u32::from(b'0'), false, true, ctrl_win), Decision::Pass);
        assert_eq!(swallowed, None);

        // Injected key up while a real key is swallowed must not clear swallowed state.
        assert_eq!(decide(&list, &mut swallowed, u32::from(b'0'), false, false, ctrl_win), Decision::Fire(0));
        assert_eq!(decide(&list, &mut swallowed, u32::from(b'0'), true, true, ModState::default()), Decision::Pass);
        assert_eq!(swallowed, Some(u32::from(b'0')));
    }

    #[test]
    fn key_up_after_swallowed_key_down_is_swallowed_too() {
        let list = chords(&["ctrl+win+n"]);
        let mut swallowed = None;
        let ctrl_win = ModState { lctrl: true, lwin: true, ..ModState::default() };

        // Key down fires and records the key.
        assert_eq!(decide(&list, &mut swallowed, u32::from(b'N'), false, false, ctrl_win), Decision::Fire(0));
        // Auto-repeat while held is swallowed without firing again.
        assert_eq!(decide(&list, &mut swallowed, u32::from(b'N'), false, false, ctrl_win), Decision::Swallow);
        // Key up is swallowed even if modifiers were released first.
        assert_eq!(decide(&list, &mut swallowed, u32::from(b'N'), true, false, ModState::default()), Decision::Swallow);
        assert_eq!(swallowed, None);
        // A later key up for the same key passes through.
        assert_eq!(decide(&list, &mut swallowed, u32::from(b'N'), true, false, ModState::default()), Decision::Pass);
    }
}
