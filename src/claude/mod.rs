//! Claude Code sessions: state transitions from documented hooks, usage from
//! the status line, and a small kept file in `data\claude.json`.
//!
//! Only session metadata is kept (id, title, folder name, state, timestamps,
//! cost, context %, model, and plan rate-limit windows). Prompts, messages,
//! tool inputs and transcript paths are never stored or logged.

pub mod hook;
pub mod panel;
pub mod settings;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::w;

use crate::config::data_dir;
use crate::kept;
use crate::log;
use crate::taskbar::tasks::TaskWindow;

/// A session with no events for 12 hours is considered gone.
pub const EXPIRY_SECS: i64 = 12 * 3600;
/// Cap the kept file size: at most this many sessions are stored.
pub const MAX_SESSIONS: usize = 32;

/// How long a finished turn keeps asking for attention when nobody replies.
pub const TURN_GLOW_SECS: i64 = 10 * 60;

const MAX_ID: usize = 128;
const MAX_TITLE: usize = 120;
const MAX_FOLDER: usize = 80;
const MAX_MODEL: usize = 64;

/// Named mutex serialising concurrent hook/status writes to `data\claude.json`.
const STORE_MUTEX: windows::core::PCWSTR = w!("Local\\PixelPerch.Claude.Store");
/// Bounded wait so a stuck lock can never block Claude Code.
const LOCK_WAIT_MS: u32 = 500;

/// Known AppUserModelID of Claude Desktop on Windows (fallback if Start search
/// misses it).
const CLAUDE_DESKTOP_AUMID: &str = "Claude_pzs8sxrjxfjjc!Claude";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionState {
    Waiting,
    Working,
    Done,
}

impl SessionState {
    fn sort_rank(self) -> u8 {
        match self {
            SessionState::Waiting => 0,
            SessionState::Working => 1,
            SessionState::Done => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub folder: String,
    pub state: SessionState,
    /// Unix seconds when `state` last changed (or the session first appeared).
    pub state_changed_at: i64,
    /// Unix seconds of the last hook or status event (used for 12-hour expiry).
    pub last_seen_at: i64,
    /// Unix seconds when Claude finished its turn; gone once the user replies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_ended_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_pct: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl Session {
    /// Best short label for the session: its title, else folder name, else id.
    pub fn display_title(&self) -> &str {
        if !self.title.is_empty() {
            &self.title
        } else if !self.folder.is_empty() {
            &self.folder
        } else {
            &self.id
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RateWindow {
    pub used_pct: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RateLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub five_hour: Option<RateWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seven_day: Option<RateWindow>,
}

impl RateLimits {
    pub fn is_empty(&self) -> bool {
        self.five_hour.is_none() && self.seven_day.is_none()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClaudeStore {
    #[serde(default)]
    pub sessions: Vec<Session>,
    #[serde(default)]
    pub rate_limits: RateLimits,
}

// --- Deserialization shapes (only the fields we keep; prompts/messages/tool inputs are ignored) ---

#[derive(Deserialize)]
struct HookInput {
    session_id: Option<String>,
    hook_event_name: Option<String>,
    cwd: Option<String>,
    session_title: Option<String>,
    model: Option<String>,
    notification_type: Option<String>,
    #[serde(default)]
    background_tasks: Option<Vec<HookTask>>,
}

#[derive(Deserialize)]
struct HookTask {
    #[serde(rename = "type")]
    kind: Option<String>,
}

/// Whether Claude is only pausing until its own agents report back. A shell
/// task doesn't count: it may be a server that never ends.
fn waits_for_agents(tasks: Option<&[HookTask]>) -> bool {
    tasks.unwrap_or_default().iter().any(|t| matches!(t.kind.as_deref(), Some("subagent" | "workflow" | "teammate")))
}

#[derive(Deserialize)]
struct StatusInput {
    session_id: Option<String>,
    session_name: Option<String>,
    cwd: Option<String>,
    workspace: Option<StatusWorkspace>,
    model: Option<StatusModel>,
    cost: Option<StatusCost>,
    context_window: Option<StatusContext>,
    rate_limits: Option<StatusRateLimits>,
}

#[derive(Deserialize)]
struct StatusWorkspace {
    current_dir: Option<String>,
    project_dir: Option<String>,
}

#[derive(Deserialize)]
struct StatusModel {
    id: Option<String>,
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct StatusCost {
    total_cost_usd: Option<f64>,
}

#[derive(Deserialize)]
struct StatusContext {
    used_percentage: Option<f64>,
}

#[derive(Deserialize)]
struct StatusRateLimits {
    five_hour: Option<StatusRateWindow>,
    seven_day: Option<StatusRateWindow>,
}

#[derive(Deserialize)]
struct StatusRateWindow {
    used_percentage: Option<f64>,
    resets_at: Option<i64>,
}

pub fn now_unix_s() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn clean_str(s: &str, max: usize) -> String {
    s.trim().chars().filter(|c| !c.is_control()).take(max).collect()
}

/// The leaf folder name from a working directory path (`C:\a\b` -> `"b"`).
pub fn folder_name(cwd: &str) -> String {
    let trimmed = cwd.trim().trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return clean_str(cwd, MAX_FOLDER);
    }
    let leaf = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed);
    // Drive root like "C:" -> "C:\"
    if leaf.len() == 2 && leaf.as_bytes()[0].is_ascii_alphabetic() && leaf.as_bytes()[1] == b':' {
        return format!("{leaf}\\");
    }
    clean_str(leaf, MAX_FOLDER)
}

/// Whether a `Notification` hook's `notification_type` means Claude is waiting
/// for user input.
pub fn is_waiting_notification(notification_type: &str) -> bool {
    matches!(
        notification_type,
        "permission_prompt"
            | "idle_prompt"
            | "elicitation_dialog"
            | "elicitation_url_dialog"
            | "agent_needs_input"
    )
}

fn find_or_insert<'a>(store: &'a mut ClaudeStore, id: String, state: SessionState, now_s: i64) -> &'a mut Session {
    if let Some(pos) = store.sessions.iter().position(|s| s.id == id) {
        return &mut store.sessions[pos];
    }
    store.sessions.push(Session {
        id,
        title: String::new(),
        folder: String::new(),
        state,
        state_changed_at: now_s,
        last_seen_at: now_s,
        turn_ended_at: None,
        cost_usd: None,
        context_pct: None,
        model: None,
    });
    store.sessions.last_mut().expect("just pushed")
}

/// Applies one documented Claude Code hook JSON event to `store`.
/// Returns `true` if the store changed; `false` on malformed or ignored input.
pub fn apply_hook(store: &mut ClaudeStore, input: &[u8], now_s: i64) -> bool {
    let Ok(ev) = serde_json::from_slice::<HookInput>(input) else {
        return false;
    };
    let id = match ev.session_id.as_deref().map(|s| clean_str(s, MAX_ID)) {
        Some(id) if !id.is_empty() => id,
        _ => return false,
    };
    let Some(event) = ev.hook_event_name.as_deref() else {
        return false;
    };

    let next_state = match event {
        "SessionStart" => SessionState::Done,
        "UserPromptSubmit" | "PreToolUse" => SessionState::Working,
        "PermissionRequest" => SessionState::Waiting,
        "Notification" => {
            if !ev.notification_type.as_deref().is_some_and(is_waiting_notification) {
                return false;
            }
            SessionState::Waiting
        }
        "Stop" => SessionState::Done,
        "SessionEnd" => {
            let before = store.sessions.len();
            store.sessions.retain(|s| s.id != id);
            prune(store, now_s);
            return store.sessions.len() != before;
        }
        _ => return false,
    };

    let existed = store.sessions.iter().any(|s| s.id == id);
    let session = find_or_insert(store, id, next_state, now_s);
    if existed && session.state != next_state {
        session.state = next_state;
        session.state_changed_at = now_s;
    }
    session.last_seen_at = now_s;
    session.turn_ended_at = (event == "Stop" && !waits_for_agents(ev.background_tasks.as_deref())).then_some(now_s);

    if let Some(cwd) = ev.cwd.as_deref() {
        let folder = folder_name(cwd);
        if !folder.is_empty() {
            session.folder = folder;
        }
    }
    if let Some(title) = ev.session_title.as_deref() {
        let title = clean_str(title, MAX_TITLE);
        if !title.is_empty() {
            session.title = title;
        }
    }
    if let Some(model) = ev.model.as_deref() {
        let model = clean_str(model, MAX_MODEL);
        if !model.is_empty() {
            session.model = Some(model);
        }
    }

    prune(store, now_s);
    true
}

fn parse_rate_window(w: &StatusRateWindow) -> Option<RateWindow> {
    let pct = w.used_percentage.filter(|v| v.is_finite() && *v >= 0.0)?;
    Some(RateWindow { used_pct: pct.clamp(0.0, 100.0) as f32, resets_at: w.resets_at })
}

/// Formats the short one-line status printed back to Claude Code's status line.
pub fn format_status_line(model: Option<&str>, context_pct: Option<f32>) -> String {
    match (model.filter(|m| !m.is_empty()), context_pct) {
        (Some(m), Some(p)) => format!("[{m}] {}% context", p.round() as u32),
        (Some(m), None) => format!("[{m}]"),
        (None, Some(p)) => format!("{}% context", p.round() as u32),
        (None, None) => String::new(),
    }
}

/// Applies one documented Claude Code status line JSON payload to `store`.
/// Returns `Some(line)` to print to stdout, or `None` if the input is malformed.
pub fn apply_status(store: &mut ClaudeStore, input: &[u8], now_s: i64) -> Option<String> {
    let st: StatusInput = serde_json::from_slice(input).ok()?;

    let model = st
        .model
        .as_ref()
        .and_then(|m| {
            m.display_name
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or(m.id.as_deref())
        })
        .map(|s| clean_str(s, MAX_MODEL))
        .filter(|s| !s.is_empty());

    let context_pct = st
        .context_window
        .as_ref()
        .and_then(|c| c.used_percentage)
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| v.clamp(0.0, 100.0) as f32);

    let cost_usd = st
        .cost
        .as_ref()
        .and_then(|c| c.total_cost_usd)
        .filter(|v| v.is_finite() && *v >= 0.0);

    let cwd = st
        .workspace
        .as_ref()
        .and_then(|w| w.current_dir.as_deref().or(w.project_dir.as_deref()))
        .or(st.cwd.as_deref());

    if let Some(id) = st.session_id.as_deref().map(|s| clean_str(s, MAX_ID)).filter(|s| !s.is_empty()) {
        let session = find_or_insert(store, id, SessionState::Done, now_s);
        session.last_seen_at = now_s;
        if let Some(name) = st.session_name.as_deref().map(|s| clean_str(s, MAX_TITLE)).filter(|s| !s.is_empty()) {
            session.title = name;
        }
        if let Some(dir) = cwd {
            let folder = folder_name(dir);
            if !folder.is_empty() {
                session.folder = folder;
            }
        }
        if let Some(ref m) = model {
            session.model = Some(m.clone());
        }
        if let Some(cost) = cost_usd {
            session.cost_usd = Some(cost);
        }
        if let Some(pct) = context_pct {
            session.context_pct = Some(pct);
        }
    }

    if let Some(rl) = st.rate_limits.as_ref() {
        if let Some(w) = rl.five_hour.as_ref().and_then(parse_rate_window) {
            store.rate_limits.five_hour = Some(w);
        }
        if let Some(w) = rl.seven_day.as_ref().and_then(parse_rate_window) {
            store.rate_limits.seven_day = Some(w);
        }
    }

    prune(store, now_s);
    Some(format_status_line(model.as_deref(), context_pct))
}

/// Drops sessions inactive for 12 hours, drops expired rate-limit windows,
/// and caps the number of stored sessions.
pub fn prune(store: &mut ClaudeStore, now_s: i64) {
    store.sessions.retain(|s| now_s.saturating_sub(s.last_seen_at) < EXPIRY_SECS);
    if store.sessions.len() > MAX_SESSIONS {
        store.sessions.sort_by(|a, b| {
            a.state
                .sort_rank()
                .cmp(&b.state.sort_rank())
                .then_with(|| b.last_seen_at.cmp(&a.last_seen_at))
        });
        store.sessions.truncate(MAX_SESSIONS);
    }
    if let Some(w) = store.rate_limits.five_hour
        && w.resets_at.is_some_and(|t| t <= now_s)
    {
        store.rate_limits.five_hour = None;
    }
    if let Some(w) = store.rate_limits.seven_day
        && w.resets_at.is_some_and(|t| t <= now_s)
    {
        store.rate_limits.seven_day = None;
    }
}

/// Active sessions ordered waiting first, then working, then done; newest
/// state change first within each group.
pub fn sorted_sessions(store: &ClaudeStore, now_s: i64) -> Vec<&Session> {
    let mut list: Vec<&Session> = store
        .sessions
        .iter()
        .filter(|s| now_s.saturating_sub(s.last_seen_at) < EXPIRY_SECS)
        .collect();
    list.sort_by(|a, b| {
        a.state
            .sort_rank()
            .cmp(&b.state.sort_rank())
            .then_with(|| b.state_changed_at.cmp(&a.state_changed_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    list
}

/// Snapshot of session id -> state, for spotting transitions to `Waiting`.
pub fn state_map(store: &ClaudeStore) -> HashMap<String, SessionState> {
    store.sessions.iter().map(|s| (s.id.clone(), s.state)).collect()
}

/// Until when (Unix seconds) a finished turn makes the thin line flash, if any
/// session's turn ended less than `TURN_GLOW_SECS` ago.
pub fn your_turn_until(store: &ClaudeStore, now_s: i64) -> Option<i64> {
    store.sessions.iter().filter_map(|s| s.turn_ended_at).max().map(|t| t + TURN_GLOW_SECS).filter(|&until| until > now_s)
}

/// Sessions that are `Waiting` in `after` and were not `Waiting` in `before`.
/// Returns `(display_title, folder)` for each.
pub fn newly_waiting(before: &HashMap<String, SessionState>, after: &ClaudeStore) -> Vec<(String, String)> {
    after
        .sessions
        .iter()
        .filter(|s| s.state == SessionState::Waiting && before.get(&s.id) != Some(&SessionState::Waiting))
        .map(|s| (s.display_title().to_string(), s.folder.clone()))
        .collect()
}

/// Short USD cost label (`$0.04`, `$1.25`).
pub fn format_cost(usd: f64) -> String {
    if !usd.is_finite() || usd < 0.0 {
        return "$0.00".into();
    }
    if usd < 0.01 && usd > 0.0 {
        "<$0.01".into()
    } else {
        format!("${usd:.2}")
    }
}

/// Short time remaining until a rate-limit window resets (`"2h 15m"`, `"3d 4h"`).
pub fn format_reset(resets_at: i64, now_s: i64) -> Option<String> {
    let rem = resets_at - now_s;
    if rem <= 0 {
        return None;
    }
    let mins = (rem + 59) / 60;
    let hours = mins / 60;
    let days = hours / 24;
    if days > 0 {
        let h = hours % 24;
        Some(if h > 0 { format!("{days}d {h}h") } else { format!("{days}d") })
    } else if hours > 0 {
        let m = mins % 60;
        Some(if m > 0 { format!("{hours}h {m}m") } else { format!("{hours}h") })
    } else {
        Some(format!("{mins}m"))
    }
}

// --- Storage ---------------------------------------------------------------

pub fn store_path() -> PathBuf {
    data_dir().join("claude.json")
}

/// Runs `f` while holding a bounded cross-process mutex so parallel hooks
/// never race on `claude.json`.
fn with_lock<T>(f: impl FnOnce() -> T) -> T {
    unsafe {
        let handle = CreateMutexW(None, false, STORE_MUTEX).ok();
        let locked = handle.is_some_and(|h| {
            let r = WaitForSingleObject(h, LOCK_WAIT_MS);
            r == WAIT_OBJECT_0 || r == WAIT_ABANDONED
        });
        let out = f();
        if let Some(h) = handle {
            if locked {
                let _ = ReleaseMutex(h);
            }
            let _ = CloseHandle(h);
        }
        out
    }
}

pub fn load_store() -> ClaudeStore {
    let now = now_unix_s();
    let mut store: ClaudeStore = with_lock(|| kept::load(&store_path()));
    prune(&mut store, now);
    store
}

/// Atomically loads `claude.json`, mutates it via `f`, and saves if `f` says
/// it changed.
pub fn update_store<T>(f: impl FnOnce(&mut ClaudeStore) -> (bool, T)) -> T {
    with_lock(|| {
        let path = store_path();
        let mut store: ClaudeStore = kept::load(&path);
        let (changed, out) = f(&mut store);
        if changed
            && let Err(e) = kept::save(&path, &store)
        {
            log::debug(&format!("claude: saving store failed: {e}"));
        }
        out
    })
}

// --- Opening a session -----------------------------------------------------

fn exe_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

fn is_claude_desktop(w: &TaskWindow) -> bool {
    if exe_name(&w.exe).eq_ignore_ascii_case("claude.exe") {
        return true;
    }
    w.aumid.as_deref().is_some_and(|id| {
        id.eq_ignore_ascii_case("Claude")
            || id.to_ascii_lowercase().starts_with("claude_")
            || id.to_ascii_lowercase().ends_with("!claude")
    })
}

/// Picks the best open window to bring forward for a session: Claude Desktop
/// first, else a window whose title mentions Claude (preferring one that also
/// mentions the session's title or folder).
pub fn pick_window(tasks: &[TaskWindow], title: &str, folder: &str) -> Option<isize> {
    if let Some(w) = tasks.iter().find(|w| is_claude_desktop(w)) {
        return Some(w.hwnd);
    }
    let title_l = title.to_ascii_lowercase();
    let folder_l = folder.to_ascii_lowercase();
    let has_claude = |w: &&TaskWindow| w.title.to_ascii_lowercase().contains("claude");
    if (!title_l.is_empty() || !folder_l.is_empty())
        && let Some(w) = tasks.iter().filter(has_claude).find(|w| {
            let t = w.title.to_ascii_lowercase();
            (!title_l.is_empty() && t.contains(&title_l)) || (!folder_l.is_empty() && t.contains(&folder_l))
        })
    {
        return Some(w.hwnd);
    }
    tasks.iter().find(has_claude).map(|w| w.hwnd)
}

/// Brings Claude Desktop (or an open Claude terminal window) forward. If none
/// is running, launches Claude Desktop via its Start app entry.
pub fn open_session(title: &str, folder: &str) {
    let tasks = crate::taskbar::winwatch::enum_tasks();
    if let Some(hwnd) = pick_window(&tasks, title, folder) {
        crate::taskbar::winwatch::activate(hwnd);
        return;
    }
    crate::net::spawn("claude-open", || {
        let aumid = crate::search::shell::app_list()
            .into_iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("Claude"))
            .map(|(_, id)| id)
            .unwrap_or_else(|| CLAUDE_DESKTOP_AUMID.to_string());
        if !crate::taskbar::pins::launch_app(&aumid) {
            log::debug("claude: could not launch Claude desktop app");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_documented_hook_event_updates_state_and_drops_secrets() {
        let mut s = ClaudeStore::default();
        let t0 = 1_700_000_000;

        // 1. SessionStart
        assert!(apply_hook(
            &mut s,
            br#"{
                "session_id": "sess-1",
                "hook_event_name": "SessionStart",
                "source": "startup",
                "cwd": "C:\\workspace\\PixelPerch",
                "model": "claude-opus-4-6",
                "session_title": "Claude tab",
                "transcript_path": "C:\\Users\\me\\.claude\\projects\\secret-transcript.jsonl"
            }"#,
            t0,
        ));
        assert_eq!(s.sessions.len(), 1);
        assert_eq!(s.sessions[0].state, SessionState::Done);
        assert_eq!(s.sessions[0].title, "Claude tab");
        assert_eq!(s.sessions[0].folder, "PixelPerch");
        assert_eq!(s.sessions[0].model.as_deref(), Some("claude-opus-4-6"));

        // 2. UserPromptSubmit -> Working (prompt text MUST NOT be kept)
        assert!(apply_hook(
            &mut s,
            br#"{
                "session_id": "sess-1",
                "hook_event_name": "UserPromptSubmit",
                "cwd": "C:\\workspace\\PixelPerch",
                "prompt": "TOP_SECRET_USER_PROMPT_12345",
                "transcript_path": "/secret/path/transcript.jsonl"
            }"#,
            t0 + 10,
        ));
        assert_eq!(s.sessions[0].state, SessionState::Working);
        assert_eq!(s.sessions[0].state_changed_at, t0 + 10);

        // 3. PreToolUse -> stays Working (tool_input MUST NOT be kept)
        assert!(apply_hook(
            &mut s,
            br#"{
                "session_id": "sess-1",
                "hook_event_name": "PreToolUse",
                "cwd": "C:\\workspace\\PixelPerch",
                "tool_name": "Bash",
                "tool_input": { "command": "SUPER_SECRET_CMD_999" }
            }"#,
            t0 + 20,
        ));
        assert_eq!(s.sessions[0].state, SessionState::Working);
        assert_eq!(s.sessions[0].state_changed_at, t0 + 10, "same state keeps original change time");
        assert_eq!(s.sessions[0].last_seen_at, t0 + 20);

        // 4. PermissionRequest -> Waiting
        assert!(apply_hook(
            &mut s,
            br#"{
                "session_id": "sess-1",
                "hook_event_name": "PermissionRequest",
                "cwd": "C:\\workspace\\PixelPerch",
                "tool_name": "Bash",
                "tool_input": { "command": "rm -rf secret_stuff" }
            }"#,
            t0 + 30,
        ));
        assert_eq!(s.sessions[0].state, SessionState::Waiting);
        assert_eq!(s.sessions[0].state_changed_at, t0 + 30);

        // 5. Stop -> Done (last_assistant_message MUST NOT be kept)
        assert!(apply_hook(
            &mut s,
            br#"{
                "session_id": "sess-1",
                "hook_event_name": "Stop",
                "cwd": "C:\\workspace\\PixelPerch",
                "last_assistant_message": "SECRET_ASSISTANT_REPLY_777"
            }"#,
            t0 + 40,
        ));
        assert_eq!(s.sessions[0].state, SessionState::Done);

        // 6. Notification (waiting types -> Waiting; non-waiting -> ignored)
        assert!(!apply_hook(
            &mut s,
            br#"{
                "session_id": "sess-1",
                "hook_event_name": "Notification",
                "notification_type": "auth_success",
                "message": "SECRET_NOTIFICATION_MSG"
            }"#,
            t0 + 45,
        ));
        assert_eq!(s.sessions[0].state, SessionState::Done);

        for ty in ["permission_prompt", "idle_prompt", "elicitation_dialog"] {
            assert!(apply_hook(
                &mut s,
                format!(
                    r#"{{"session_id":"sess-1","hook_event_name":"Notification","notification_type":"{ty}","message":"SECRET_MSG_{ty}"}}"#
                )
                .as_bytes(),
                t0 + 50,
            ));
            assert_eq!(s.sessions[0].state, SessionState::Waiting, "{ty}");
        }

        // Verify NO prompt, tool input, message or transcript path was stored anywhere.
        let json = serde_json::to_string(&s).unwrap();
        for forbidden in [
            "TOP_SECRET_USER_PROMPT_12345",
            "SUPER_SECRET_CMD_999",
            "rm -rf secret_stuff",
            "SECRET_ASSISTANT_REPLY_777",
            "SECRET_NOTIFICATION_MSG",
            "SECRET_MSG_permission_prompt",
            "secret-transcript.jsonl",
            "transcript.jsonl",
        ] {
            assert!(!json.contains(forbidden), "leaked {forbidden} into store: {json}");
        }

        // 7. SessionEnd -> removed
        assert!(apply_hook(
            &mut s,
            br#"{"session_id": "sess-1", "hook_event_name": "SessionEnd", "reason": "other"}"#,
            t0 + 60,
        ));
        assert!(s.sessions.is_empty());
    }

    #[test]
    fn malformed_hook_and_status_inputs_do_nothing() {
        let mut s = ClaudeStore::default();
        assert!(!apply_hook(&mut s, b"{not json", 100));
        assert!(!apply_hook(&mut s, b"", 100));
        assert!(!apply_hook(&mut s, br#"{"hook_event_name":"Stop"}"#, 100));
        assert!(!apply_hook(&mut s, br#"{"session_id":"x","hook_event_name":"Unknown"}"#, 100));
        assert!(apply_status(&mut s, b"{bad", 100).is_none());
        assert!(apply_status(&mut s, b"", 100).is_none());
        assert!(s.sessions.is_empty());
    }

    #[test]
    fn status_line_updates_usage_with_and_without_rate_limits() {
        let mut s = ClaudeStore::default();
        let t0 = 1_700_000_000;

        // Without rate_limits
        let line = apply_status(
            &mut s,
            br#"{
                "session_id": "s1",
                "session_name": "Fix dock crash",
                "cwd": "/Users/me/PixelPerch",
                "transcript_path": "/secret/transcript.jsonl",
                "model": { "id": "claude-sonnet-4-6", "display_name": "Sonnet" },
                "cost": { "total_cost_usd": 0.1234 },
                "context_window": { "used_percentage": 37.6 }
            }"#,
            t0,
        )
        .unwrap();
        assert_eq!(line, "[Sonnet] 38% context");
        assert_eq!(s.sessions.len(), 1);
        assert_eq!(s.sessions[0].title, "Fix dock crash");
        assert_eq!(s.sessions[0].folder, "PixelPerch");
        assert_eq!(s.sessions[0].model.as_deref(), Some("Sonnet"));
        assert_eq!(s.sessions[0].cost_usd, Some(0.1234));
        assert_eq!(s.sessions[0].context_pct, Some(37.6));
        assert!(s.rate_limits.is_empty());

        // With rate_limits (and null used_percentage early in another session)
        let line2 = apply_status(
            &mut s,
            format!(
                r#"{{
                    "session_id": "s1",
                    "model": {{ "display_name": "Opus" }},
                    "cost": {{ "total_cost_usd": 0.45 }},
                    "context_window": {{ "used_percentage": null }},
                    "rate_limits": {{
                        "five_hour": {{ "used_percentage": 23.5, "resets_at": {} }},
                        "seven_day": {{ "used_percentage": 41.2, "resets_at": {} }}
                    }}
                }}"#,
                t0 + 7200,
                t0 + 3 * 86_400
            )
            .as_bytes(),
            t0 + 10,
        )
        .unwrap();
        assert_eq!(line2, "[Opus]");
        assert_eq!(s.rate_limits.five_hour, Some(RateWindow { used_pct: 23.5, resets_at: Some(t0 + 7200) }));
        assert_eq!(s.rate_limits.seven_day, Some(RateWindow { used_pct: 41.2, resets_at: Some(t0 + 3 * 86_400) }));
        assert!(!serde_json::to_string(&s).unwrap().contains("transcript.jsonl"));
    }

    #[test]
    fn expired_sessions_and_reset_windows_are_dropped_after_twelve_hours() {
        let mut s = ClaudeStore::default();
        let t0 = 1_700_000_000;
        apply_hook(&mut s, br#"{"session_id":"old","hook_event_name":"UserPromptSubmit"}"#, t0);
        apply_hook(&mut s, br#"{"session_id":"fresh","hook_event_name":"UserPromptSubmit"}"#, t0 + EXPIRY_SECS - 60);
        s.rate_limits.five_hour = Some(RateWindow { used_pct: 50.0, resets_at: Some(t0 + 100) });
        s.rate_limits.seven_day = Some(RateWindow { used_pct: 20.0, resets_at: Some(t0 + EXPIRY_SECS + 500) });

        prune(&mut s, t0 + EXPIRY_SECS);
        assert_eq!(s.sessions.len(), 1);
        assert_eq!(s.sessions[0].id, "fresh");
        assert!(s.rate_limits.five_hour.is_none());
        assert!(s.rate_limits.seven_day.is_some());
    }

    #[test]
    fn a_finished_turn_asks_for_attention_until_the_user_replies_or_ten_minutes_pass() {
        let t0 = 1_700_000_000;
        let mut s = ClaudeStore::default();
        apply_hook(&mut s, br#"{"session_id":"a","hook_event_name":"SessionStart"}"#, t0);
        assert_eq!(your_turn_until(&s, t0), None, "opening a session is not a finished turn");

        apply_hook(&mut s, br#"{"session_id":"a","hook_event_name":"Stop","background_tasks":[]}"#, t0 + 10);
        assert_eq!(your_turn_until(&s, t0 + 11), Some(t0 + 10 + TURN_GLOW_SECS));
        assert_eq!(your_turn_until(&s, t0 + 10 + TURN_GLOW_SECS), None);

        apply_hook(&mut s, br#"{"session_id":"a","hook_event_name":"UserPromptSubmit"}"#, t0 + 20);
        assert_eq!(your_turn_until(&s, t0 + 21), None);

        // Claude goes on by itself once its agents are done; a server may run for ever.
        apply_hook(&mut s, br#"{"session_id":"a","hook_event_name":"Stop","background_tasks":[{"type":"subagent"}]}"#, t0 + 30);
        assert_eq!(your_turn_until(&s, t0 + 31), None);
        apply_hook(&mut s, br#"{"session_id":"a","hook_event_name":"Stop","background_tasks":[{"type":"shell"}]}"#, t0 + 40);
        assert!(your_turn_until(&s, t0 + 41).is_some());
    }

    #[test]
    fn sessions_sort_waiting_then_working_then_done_and_detect_newly_waiting() {
        let mut s = ClaudeStore::default();
        let t0 = 1_700_000_000;
        apply_hook(&mut s, br#"{"session_id":"a","hook_event_name":"Stop","session_title":"Done one"}"#, t0 + 30);
        apply_hook(&mut s, br#"{"session_id":"b","hook_event_name":"UserPromptSubmit","session_title":"Working one"}"#, t0 + 20);
        let before = state_map(&s);

        apply_hook(&mut s, br#"{"session_id":"c","hook_event_name":"PermissionRequest","session_title":"Waiting one","cwd":"C:\\dev\\app"}"#, t0 + 10);
        let ordered: Vec<&str> = sorted_sessions(&s, t0 + 40).into_iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ordered, ["c", "b", "a"]);

        assert_eq!(newly_waiting(&before, &s), vec![("Waiting one".into(), "app".into())]);
        // Already waiting: not newly waiting again.
        let after = state_map(&s);
        assert!(newly_waiting(&after, &s).is_empty());
    }

    #[test]
    fn folder_name_handles_windows_unix_trailing_slashes_and_roots() {
        assert_eq!(folder_name(r"C:\workspace\PixelPerch\"), "PixelPerch");
        assert_eq!(folder_name("/home/user/my-app"), "my-app");
        assert_eq!(folder_name(r"C:\"), r"C:\");
        assert_eq!(folder_name(""), "");
    }

    #[test]
    fn pick_window_prefers_claude_desktop_then_matching_terminal() {
        let win = |hwnd: isize, title: &str, exe: &str, aumid: Option<&str>| TaskWindow {
            hwnd,
            title: title.into(),
            exe: exe.into(),
            aumid: aumid.map(String::from),
        };
        let tasks = vec![
            win(1, "Windows Terminal — Claude Code (PixelPerch)", r"C:\WindowsTerminal.exe", None),
            win(2, "Claude", r"C:\Users\me\AppData\Local\AnthropicClaude\claude.exe", Some("Claude_pzs8sxrjxfjjc!Claude")),
        ];
        assert_eq!(pick_window(&tasks, "Refactor", "PixelPerch"), Some(2));
        // Without Claude Desktop, prefers matching terminal.
        let terms = vec![
            win(10, "Claude Code — other", r"C:\WindowsTerminal.exe", None),
            win(11, "Claude Code — PixelPerch", r"C:\WindowsTerminal.exe", None),
        ];
        assert_eq!(pick_window(&terms, "Refactor", "PixelPerch"), Some(11));
        assert_eq!(pick_window(&[win(20, "Notepad", r"C:\notepad.exe", None)], "x", "y"), None);
    }

    #[test]
    fn cost_and_reset_formatting() {
        assert_eq!(format_cost(0.0), "$0.00");
        assert_eq!(format_cost(0.003), "<$0.01");
        assert_eq!(format_cost(0.184), "$0.18");
        assert_eq!(format_cost(2.5), "$2.50");
        assert_eq!(format_reset(1000, 1000), None);
        assert_eq!(format_reset(1000 + 300, 1000).as_deref(), Some("5m"));
        assert_eq!(format_reset(1000 + 2 * 3600 + 15 * 60, 1000).as_deref(), Some("2h 15m"));
        assert_eq!(format_reset(1000 + 3 * 86_400 + 4 * 3600, 1000).as_deref(), Some("3d 4h"));
    }
}
