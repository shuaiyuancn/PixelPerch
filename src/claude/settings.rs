//! Connecting and disconnecting PixelPerch in Claude Code's `settings.json`.
//!
//! Respects `CLAUDE_CONFIG_DIR` (falling back to `%USERPROFILE%\.claude`).
//! Always backs up `settings.json` before modifying it, keeps every other key
//! and hook intact, refuses if a non-PixelPerch `statusLine` is already set,
//! and removes only what PixelPerch added on disconnect.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::hook::{HOOK_ARG, STATUS_ARG};
use crate::i18n::tr;

/// Documented Claude Code hook events PixelPerch listens to.
pub const HOOK_EVENTS: [&str; 7] = [
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PermissionRequest",
    "Notification",
    "Stop",
    "SessionEnd",
];

const BACKUP_NAME: &str = "settings.json.pixelperch.bak";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Connected,
    /// Connected to another path (the exe was moved); connecting again updates it.
    Moved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectError {
    /// Another `statusLine` command is already configured in `settings.json`.
    ExistingStatusLine,
    /// `settings.json` is not a valid JSON object.
    InvalidJson,
    /// Could not find the settings folder or read/write the file.
    Io(String),
}

impl ConnectError {
    /// One short plain-English sentence for the tab.
    pub fn message(&self) -> String {
        match self {
            ConnectError::ExistingStatusLine => tr("Claude Code already has a status line set.").into(),
            ConnectError::InvalidJson => tr("Claude Code's settings.json couldn't be read.").into(),
            ConnectError::Io(_) => tr("Couldn't update Claude Code's settings.").into(),
        }
    }
}

/// Resolves Claude Code's `settings.json` path from environment variables.
pub fn resolve_settings_path(claude_config_dir: Option<OsString>, userprofile: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    if let Some(dir) = claude_config_dir.filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir).join("settings.json"));
    }
    let base = userprofile.filter(|d| !d.is_empty()).or_else(|| home.filter(|d| !d.is_empty()))?;
    Some(PathBuf::from(base).join(".claude").join("settings.json"))
}

pub fn settings_path() -> Option<PathBuf> {
    resolve_settings_path(
        std::env::var_os("CLAUDE_CONFIG_DIR"),
        std::env::var_os("USERPROFILE"),
        std::env::var_os("HOME"),
    )
}

/// The shell command string for `statusLine.command`. Uses forward slashes so
/// Git Bash on Windows does not strip path separators.
pub fn status_command(exe: &Path) -> String {
    let path = exe.to_string_lossy().replace('\\', "/");
    if path.contains(' ') {
        format!("\"{path}\" {STATUS_ARG}")
    } else {
        format!("{path} {STATUS_ARG}")
    }
}

/// One documented exec-form command hook entry for `exe`.
fn hook_handler(exe: &Path) -> Value {
    json!({
        "type": "command",
        "command": exe.to_string_lossy(),
        "args": [HOOK_ARG],
        "async": true,
    })
}

fn hook_group(exe: &Path) -> Value {
    json!({
        "hooks": [hook_handler(exe)]
    })
}

fn status_line_value(exe: &Path) -> Value {
    json!({
        "type": "command",
        "command": status_command(exe),
    })
}

/// Whether a single hook handler object belongs to PixelPerch (current or old path).
fn is_our_hook_handler(v: &Value) -> bool {
    let Some(obj) = v.as_object() else { return false };
    if obj.get("type").and_then(Value::as_str) != Some("command") {
        return false;
    }
    if obj
        .get("args")
        .and_then(Value::as_array)
        .is_some_and(|args| args.iter().any(|a| a.as_str() == Some(HOOK_ARG)))
    {
        return true;
    }
    obj.get("command").and_then(Value::as_str).is_some_and(|c| c.contains(HOOK_ARG))
}

/// Whether a single hook handler belongs to PixelPerch at `exe`.
fn is_our_hook_handler_for(v: &Value, exe: &Path) -> bool {
    let Some(obj) = v.as_object() else { return false };
    is_our_hook_handler(v)
        && obj
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|c| same_path(c, exe))
}

/// Whether a `statusLine` value belongs to PixelPerch (current or old path).
fn is_our_status_line(v: &Value) -> bool {
    let Some(obj) = v.as_object() else { return false };
    obj.get("type").and_then(Value::as_str) == Some("command")
        && obj.get("command").and_then(Value::as_str).is_some_and(|c| c.contains(STATUS_ARG))
}

fn is_our_status_line_for(v: &Value, exe: &Path) -> bool {
    is_our_status_line(v)
        && v.get("command")
            .and_then(Value::as_str)
            .is_some_and(|c| c.eq_ignore_ascii_case(&status_command(exe)))
}

fn same_path(a: &str, exe: &Path) -> bool {
    let norm = |s: &str| s.replace('/', "\\").to_ascii_lowercase();
    norm(a) == norm(&exe.to_string_lossy())
}

/// Checks whether `root` has PixelPerch's hooks and status line configured.
pub fn inspect(root: &Value, exe: &Path) -> ConnectionState {
    let Some(obj) = root.as_object() else {
        return ConnectionState::Disconnected;
    };
    let hooks_obj = obj.get("hooks").and_then(Value::as_object);
    let has_any_hook = hooks_obj.is_some_and(|h| {
        h.values().any(|arr| {
            arr.as_array().is_some_and(|groups| {
                groups.iter().any(|g| {
                    g.get("hooks")
                        .and_then(Value::as_array)
                        .is_some_and(|hs| hs.iter().any(is_our_hook_handler))
                })
            })
        })
    });
    let has_our_status = obj.get("statusLine").is_some_and(is_our_status_line);
    if !has_any_hook && !has_our_status {
        return ConnectionState::Disconnected;
    }

    let all_hooks_current = hooks_obj.is_some_and(|h| {
        HOOK_EVENTS.iter().all(|ev| {
            h.get(*ev)
                .and_then(Value::as_array)
                .is_some_and(|groups| {
                    groups.iter().any(|g| {
                        g.get("hooks")
                            .and_then(Value::as_array)
                            .is_some_and(|hs| hs.iter().any(|h| is_our_hook_handler_for(h, exe)))
                    })
                })
        })
    });
    let status_current = obj.get("statusLine").is_some_and(|s| is_our_status_line_for(s, exe));
    if all_hooks_current && status_current {
        ConnectionState::Connected
    } else {
        ConnectionState::Moved
    }
}

/// Removes all PixelPerch hook entries and PixelPerch's `statusLine` from `root`,
/// pruning any empty arrays/objects that PixelPerch created.
pub fn remove(root: &mut Value) {
    let Some(obj) = root.as_object_mut() else {
        return;
    };
    if obj.get("statusLine").is_some_and(is_our_status_line) {
        obj.remove("statusLine");
    }
    let drop_hooks = if let Some(hooks) = obj.get_mut("hooks").and_then(Value::as_object_mut) {
        let mut empty_events = Vec::new();
        for (event, val) in hooks.iter_mut() {
            if let Some(groups) = val.as_array_mut() {
                groups.retain_mut(|group| {
                    let Some(hs) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                        return true;
                    };
                    let had_ours = hs.iter().any(is_our_hook_handler);
                    if !had_ours {
                        return true;
                    }
                    hs.retain(|h| !is_our_hook_handler(h));
                    !hs.is_empty()
                });
                if groups.is_empty() {
                    empty_events.push(event.clone());
                }
            }
        }
        for ev in empty_events {
            hooks.remove(&ev);
        }
        hooks.is_empty()
    } else {
        false
    };
    if drop_hooks {
        obj.remove("hooks");
    }
}

/// Merges PixelPerch's hooks and `statusLine` for `exe` into `root`.
/// Refuses without mutating `root` if a non-PixelPerch `statusLine` is set.
pub fn merge(root: &mut Value, exe: &Path) -> Result<(), ConnectError> {
    let Some(obj) = root.as_object_mut() else {
        return Err(ConnectError::InvalidJson);
    };
    if let Some(existing) = obj.get("statusLine")
        && !existing.is_null()
        && !is_our_status_line(existing)
    {
        return Err(ConnectError::ExistingStatusLine);
    }

    // Remove any previous PixelPerch entries first (idempotent / exe moved).
    remove(root);

    let obj = root.as_object_mut().expect("checked object above");
    let hooks_val = obj.entry("hooks").or_insert_with(|| Value::Object(Map::new()));
    let Some(hooks) = hooks_val.as_object_mut() else {
        return Err(ConnectError::InvalidJson);
    };
    for ev in HOOK_EVENTS {
        let entry = hooks.entry(ev).or_insert_with(|| Value::Array(Vec::new()));
        let Some(arr) = entry.as_array_mut() else {
            return Err(ConnectError::InvalidJson);
        };
        arr.push(hook_group(exe));
    }
    obj.insert("statusLine".into(), status_line_value(exe));
    Ok(())
}

fn read_json(path: &Path) -> Result<Value, ConnectError> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let trimmed = text.trim_start_matches('\u{FEFF}').trim();
            if trimmed.is_empty() {
                return Ok(Value::Object(Map::new()));
            }
            let val: Value = serde_json::from_str(trimmed).map_err(|_| ConnectError::InvalidJson)?;
            if !val.is_object() {
                return Err(ConnectError::InvalidJson);
            }
            Ok(val)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Value::Object(Map::new())),
        Err(e) => Err(ConnectError::Io(e.to_string())),
    }
}

fn backup_and_write(path: &Path, root: &Value) -> Result<(), ConnectError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| ConnectError::Io(e.to_string()))?;
        if path.exists() {
            let backup = parent.join(BACKUP_NAME);
            std::fs::copy(path, &backup).map_err(|e| ConnectError::Io(e.to_string()))?;
        }
    }
    let mut text = serde_json::to_string_pretty(root).map_err(|e| ConnectError::Io(e.to_string()))?;
    text.push('\n');
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".pixelperch.tmp");
    std::fs::write(&tmp, text).map_err(|e| ConnectError::Io(e.to_string()))?;
    std::fs::rename(&tmp, path).map_err(|e| ConnectError::Io(e.to_string()))?;
    Ok(())
}

pub fn check_at(path: &Path, exe: &Path) -> ConnectionState {
    read_json(path).map_or(ConnectionState::Disconnected, |v| inspect(&v, exe))
}

pub fn connect_at(path: &Path, exe: &Path) -> Result<(), ConnectError> {
    let mut root = read_json(path)?;
    merge(&mut root, exe)?;
    backup_and_write(path, &root)
}

pub fn disconnect_at(path: &Path) -> Result<(), ConnectError> {
    if !path.exists() {
        return Ok(());
    }
    let mut root = read_json(path)?;
    remove(&mut root);
    backup_and_write(path, &root)
}

pub fn check_current() -> ConnectionState {
    let (Some(path), Ok(exe)) = (settings_path(), std::env::current_exe()) else {
        return ConnectionState::Disconnected;
    };
    check_at(&path, &exe)
}

pub fn connect_current() -> Result<(), ConnectError> {
    let path = settings_path().ok_or_else(|| ConnectError::Io("no settings path".into()))?;
    let exe = std::env::current_exe().map_err(|e| ConnectError::Io(e.to_string()))?;
    connect_at(&path, &exe)
}

pub fn disconnect_current() -> Result<(), ConnectError> {
    let path = settings_path().ok_or_else(|| ConnectError::Io("no settings path".into()))?;
    disconnect_at(&path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pixelperch-claude-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn merge_and_disconnect_round_trip_with_existing_hooks_and_keys() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("settings.json");
        let exe = Path::new(r"C:\Apps\PixelPerch\pixelperch.exe");

        let original_val = json!({
            "theme": "dark",
            "model": "opus",
            "permissions": { "allow": ["Bash(git status)"] },
            "hooks": {
                "PreToolUse": [
                    {
                        "matcher": "Bash",
                        "hooks": [
                            { "type": "command", "command": "echo check" }
                        ]
                    }
                ],
                "PostToolUse": [
                    {
                        "hooks": [
                            { "type": "command", "command": "echo done" }
                        ]
                    }
                ]
            }
        });
        let original_text = format!("{}\n", serde_json::to_string_pretty(&original_val).unwrap());
        std::fs::write(&path, &original_text).unwrap();

        assert_eq!(check_at(&path, exe), ConnectionState::Disconnected);
        connect_at(&path, exe).unwrap();
        assert_eq!(check_at(&path, exe), ConnectionState::Connected);

        // Backup matches original byte for byte.
        let backup = std::fs::read_to_string(dir.join(BACKUP_NAME)).unwrap();
        assert_eq!(backup, original_text);

        // Existing hooks and keys are preserved alongside PixelPerch's hooks.
        let merged: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(merged["theme"], "dark");
        assert_eq!(merged["hooks"]["PreToolUse"].as_array().unwrap().len(), 2);
        assert_eq!(merged["hooks"]["PostToolUse"].as_array().unwrap().len(), 1);
        for ev in HOOK_EVENTS {
            assert!(merged["hooks"][ev].is_array(), "missing {ev}");
        }
        assert_eq!(merged["statusLine"]["command"], "C:/Apps/PixelPerch/pixelperch.exe --claude-status");

        // Disconnect restores the original byte for byte.
        disconnect_at(&path).unwrap();
        assert_eq!(check_at(&path, exe), ConnectionState::Disconnected);
        let restored_text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(restored_text, original_text);
        let restored_val: Value = serde_json::from_str(&restored_text).unwrap();
        assert_eq!(restored_val, original_val);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_when_another_status_line_is_already_set() {
        let dir = temp_dir("conflict");
        let path = dir.join("settings.json");
        let exe = Path::new(r"C:\Apps\PixelPerch\pixelperch.exe");
        let original = r#"{
  "statusLine": {
    "type": "command",
    "command": "~/.claude/my-statusline.sh"
  }
}
"#;
        std::fs::write(&path, original).unwrap();

        assert_eq!(connect_at(&path, exe), Err(ConnectError::ExistingStatusLine));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original, "file must stay untouched");
        assert!(!dir.join(BACKUP_NAME).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn moving_the_exe_is_detected_and_reconnecting_updates_without_duplicating() {
        let dir = temp_dir("moved");
        let path = dir.join("settings.json");
        let old_exe = Path::new(r"C:\Old\pixelperch.exe");
        let new_exe = Path::new(r"C:\Program Files\PixelPerch\pixelperch.exe");

        connect_at(&path, old_exe).unwrap();
        assert_eq!(check_at(&path, old_exe), ConnectionState::Connected);
        assert_eq!(check_at(&path, new_exe), ConnectionState::Moved);

        connect_at(&path, new_exe).unwrap();
        assert_eq!(check_at(&path, new_exe), ConnectionState::Connected);
        let merged: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        for ev in HOOK_EVENTS {
            assert_eq!(merged["hooks"][ev].as_array().unwrap().len(), 1, "no duplicates for {ev}");
        }
        assert_eq!(
            merged["statusLine"]["command"],
            "\"C:/Program Files/PixelPerch/pixelperch.exe\" --claude-status"
        );

        disconnect_at(&path).unwrap();
        let after: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(after, json!({}));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_path_respects_claude_config_dir() {
        let p = resolve_settings_path(
            Some(OsString::from(r"D:\custom-claude")),
            Some(OsString::from(r"C:\Users\me")),
            None,
        );
        assert_eq!(p, Some(PathBuf::from(r"D:\custom-claude\settings.json")));

        let fallback = resolve_settings_path(None, Some(OsString::from(r"C:\Users\me")), None);
        assert_eq!(fallback, Some(PathBuf::from(r"C:\Users\me\.claude\settings.json")));
    }
}
