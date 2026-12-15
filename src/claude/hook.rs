//! Fast headless modes invoked by Claude Code:
//! - `pixelperch.exe --claude-hook` reads one hook JSON event from stdin.
//! - `pixelperch.exe --claude-status` reads status line JSON from stdin,
//!   records usage, and prints a short one-line status to stdout.
//!
//! Both run before any UI or COM initialisation, never block or prompt, ignore
//! malformed input, and always exit 0 so they never get in Claude's way.

use std::io::{self, Read, Write};

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};

use super::{apply_hook, apply_status, now_unix_s, update_store};
use crate::events::WM_APP_CLAUDE;
use crate::window::overlay;

pub const HOOK_ARG: &str = "--claude-hook";
pub const STATUS_ARG: &str = "--claude-status";

/// Cap stdin reads so pathological input cannot stall or exhaust memory.
const MAX_STDIN_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Hook,
    Status,
}

/// Which Claude mode `args` (including argv[0]) asks for, if any.
pub fn mode(args: &[String]) -> Option<Mode> {
    match args.get(1).map(String::as_str) {
        Some(HOOK_ARG) => Some(Mode::Hook),
        Some(STATUS_ARG) => Some(Mode::Status),
        _ => None,
    }
}

fn read_stdin() -> Vec<u8> {
    let mut buf = Vec::with_capacity(2048);
    let _ = io::stdin().take(MAX_STDIN_BYTES).read_to_end(&mut buf);
    buf
}

fn notify_running_app() {
    unsafe {
        if let Ok(hwnd) = FindWindowW(overlay::CLASS_NAME, None) {
            let _ = PostMessageW(Some(hwnd), WM_APP_CLAUDE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Runs the requested mode and returns (caller exits 0).
pub fn run(m: Mode) {
    let input = read_stdin();
    if input.is_empty() {
        return;
    }
    let now = now_unix_s();
    match m {
        Mode::Hook => {
            let changed = update_store(|store| {
                let c = apply_hook(store, &input, now);
                (c, c)
            });
            if changed {
                notify_running_app();
            }
        }
        Mode::Status => {
            let line = update_store(|store| match apply_status(store, &input, now) {
                Some(line) => (true, Some(line)),
                None => (false, None),
            });
            if let Some(line) = line {
                notify_running_app();
                if !line.is_empty() {
                    let mut out = io::stdout().lock();
                    let _ = writeln!(out, "{line}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_hook_and_status_modes() {
        let args = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(mode(&args(&["pixelperch.exe", "--claude-hook"])), Some(Mode::Hook));
        assert_eq!(mode(&args(&["pixelperch.exe", "--claude-status"])), Some(Mode::Status));
        assert_eq!(mode(&args(&["pixelperch.exe", "--settings"])), None);
        assert_eq!(mode(&args(&["pixelperch.exe"])), None);
    }
}
