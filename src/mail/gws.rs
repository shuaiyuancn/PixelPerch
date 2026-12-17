//! Locating and running the Google Workspace CLI (`gws.exe`) without a console
//! window, plus pure argument builders and error classification.

use std::collections::HashSet;
use std::io::Read;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, WaitForSingleObject};

use super::parse::{build_rsvp_patch_body, extract_ics_uid, parse_attachment_data, parse_calendar_event, parse_message, parse_message_list};
use super::{MailError, MailMessage, RsvpStatus};
use crate::log;

/// How many inbox messages to fetch.
pub const INBOX_MAX: usize = 20;
/// Worker threads used in parallel when fetching message details.
const FETCH_WORKERS: usize = 4;
/// A `gws` still running after this is ended: one stuck call (the PC slept
/// halfway) would otherwise stop the background checks for good.
const GWS_LIMIT: Duration = Duration::from_secs(60);

/// Finds `gws.exe`: uses `configured` if given, otherwise searches each `PATH`
/// directory for `gws.exe`, and for directories holding `gws.cmd` also tries
/// `node_modules\@googleworkspace\cli\bin\gws.exe` under them.
pub fn find_gws_in(configured: Option<&str>, path_dirs: &[PathBuf], exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    if let Some(raw) = configured.map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(raw);
        return exists(&p).then_some(p);
    }
    for dir in path_dirs {
        let direct = dir.join("gws.exe");
        if exists(&direct) {
            return Some(direct);
        }
        let shim = dir.join("gws.cmd");
        if exists(&shim) {
            let npm = dir
                .join("node_modules")
                .join("@googleworkspace")
                .join("cli")
                .join("bin")
                .join("gws.exe");
            if exists(&npm) {
                return Some(npm);
            }
        }
    }
    None
}

/// Locates `gws.exe` on this PC using the optional `[mail] gws` config value and `PATH`.
pub fn find_gws(configured: Option<&str>) -> Option<PathBuf> {
    let dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    find_gws_in(configured, &dirs, |p| p.is_file())
}

fn args_list_query(query: &str, max: usize) -> Vec<String> {
    vec![
        "gmail".into(),
        "users".into(),
        "messages".into(),
        "list".into(),
        "--params".into(),
        json!({ "userId": "me", "q": query, "maxResults": max }).to_string(),
        "--format".into(),
        "json".into(),
    ]
}

/// Arguments to list the latest `max` messages in `in:inbox`.
pub fn args_list_inbox(max: usize) -> Vec<String> {
    args_list_query("in:inbox", max)
}

/// Arguments to list the latest `max` unread messages in `in:inbox`.
pub fn args_list_unread(max: usize) -> Vec<String> {
    args_list_query("in:inbox is:unread", max)
}

/// Arguments to get a full message (headers, labels, and MIME parts for invites).
pub fn args_get_message(id: &str) -> Vec<String> {
    vec![
        "gmail".into(),
        "users".into(),
        "messages".into(),
        "get".into(),
        "--params".into(),
        json!({ "userId": "me", "id": id, "format": "full" }).to_string(),
        "--format".into(),
        "json".into(),
    ]
}

/// Arguments to fetch an `.ics` attachment when its bytes were not inlined.
pub fn args_get_attachment(msg_id: &str, attachment_id: &str) -> Vec<String> {
    vec![
        "gmail".into(),
        "users".into(),
        "messages".into(),
        "attachments".into(),
        "get".into(),
        "--params".into(),
        json!({ "userId": "me", "messageId": msg_id, "id": attachment_id }).to_string(),
        "--format".into(),
        "json".into(),
    ]
}

/// Arguments to archive a message by removing the `INBOX` label.
pub fn args_archive(id: &str) -> Vec<String> {
    vec![
        "gmail".into(),
        "users".into(),
        "messages".into(),
        "modify".into(),
        "--params".into(),
        json!({ "userId": "me", "id": id }).to_string(),
        "--json".into(),
        json!({ "removeLabelIds": ["INBOX"] }).to_string(),
        "--format".into(),
        "json".into(),
    ]
}

/// Arguments to move a message to Trash (never permanent delete).
pub fn args_trash(id: &str) -> Vec<String> {
    vec![
        "gmail".into(),
        "users".into(),
        "messages".into(),
        "trash".into(),
        "--params".into(),
        json!({ "userId": "me", "id": id }).to_string(),
        "--format".into(),
        "json".into(),
    ]
}

/// Arguments to find a calendar event on `primary` by its iCalendar `UID`.
pub fn args_find_event(ical_uid: &str) -> Vec<String> {
    vec![
        "calendar".into(),
        "events".into(),
        "list".into(),
        "--params".into(),
        json!({ "calendarId": "primary", "iCalUID": ical_uid }).to_string(),
        "--format".into(),
        "json".into(),
    ]
}

/// Arguments to patch a calendar event's attendees with `sendUpdates=all`.
pub fn args_patch_rsvp(event_id: &str, body_json: &str) -> Vec<String> {
    vec![
        "calendar".into(),
        "events".into(),
        "patch".into(),
        "--params".into(),
        json!({ "calendarId": "primary", "eventId": event_id, "sendUpdates": "all" }).to_string(),
        "--json".into(),
        body_json.into(),
        "--format".into(),
        "json".into(),
    ]
}

/// Classifies a non-zero `gws` exit into `NotSignedIn` vs `Failed`.
pub fn classify_gws_error(_code: Option<i32>, stdout: &str, stderr: &str) -> MailError {
    if let Ok(v) = serde_json::from_str::<Value>(stdout)
        && let Some(err) = v.get("error")
    {
        if err.get("code").and_then(Value::as_i64) == Some(401) {
            return MailError::NotSignedIn;
        }
        if let Some(reason) = err.get("reason").and_then(Value::as_str)
            && (reason.eq_ignore_ascii_case("authError") || reason.eq_ignore_ascii_case("unauthenticated"))
        {
            return MailError::NotSignedIn;
        }
    }
    let combined = format!("{stdout}\n{stderr}").to_ascii_lowercase();
    for needle in [
        "error[auth]",
        "autherror",
        "gws auth login",
        "no credentials found",
        "unauthenticated",
        "invalid_grant",
        "token has been expired or revoked",
    ] {
        if combined.contains(needle) {
            return MailError::NotSignedIn;
        }
    }
    MailError::Failed
}

/// Runs `cmd` to its end and collects its output, or ends it after `limit`
/// and returns `None`.
fn output_within(cmd: &mut Command, limit: Duration) -> std::io::Result<Option<Output>> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    // Both pipes are read while waiting: a full one would block the program.
    std::thread::scope(|s| {
        let out = s.spawn(move || read_all(out.as_mut()));
        let err = s.spawn(move || read_all(err.as_mut()));
        let waited = unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), limit.as_millis() as u32) };
        let in_time = waited == WAIT_OBJECT_0;
        if !in_time {
            let _ = child.kill();
        }
        let status = child.wait()?;
        let (stdout, stderr) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
        Ok(in_time.then_some(Output { status, stdout, stderr }))
    })
}

fn read_all(pipe: Option<&mut impl Read>) -> Vec<u8> {
    let mut buf = Vec::new();
    if let Some(p) = pipe {
        let _ = p.read_to_end(&mut buf);
    }
    buf
}

/// Runs `gws.exe` without showing a console window. Never logs mail contents.
fn run_gws(exe: &Path, label: &str, args: &[String]) -> Result<String, MailError> {
    let output = output_within(Command::new(exe).args(args).creation_flags(CREATE_NO_WINDOW.0), GWS_LIMIT)
        .map_err(|e| {
            log::debug(&format!("mail: gws {label} failed to start: {}", e.kind()));
            if e.kind() == std::io::ErrorKind::NotFound { MailError::NotFound } else { MailError::Failed }
        })?
        .ok_or_else(|| {
            log::debug(&format!("mail: gws {label} took too long and was ended"));
            MailError::Failed
        })?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() {
        return Ok(stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let kind = classify_gws_error(output.status.code(), &stdout, &stderr);
    log::debug(&format!("mail: gws {label} exited {:?} ({kind:?})", output.status.code()));
    Err(kind)
}

/// Result of comparing the current inbox and unread id lists against the cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxDiff {
    /// Inbox message ids not yet in the cache, in inbox order.
    pub new_ids: Vec<String>,
    /// Cached message ids that are no longer in `in:inbox`.
    pub gone_ids: Vec<String>,
    /// Message ids currently in `in:inbox` that have the `UNREAD` label.
    pub unread_ids: HashSet<String>,
}

/// Decides which inbox ids must be fetched, which left the inbox, and which
/// are currently unread.
pub fn diff_inbox(cached_ids: &HashSet<String>, inbox_ids: &[String], unread_list: &[String]) -> InboxDiff {
    let inbox_set: HashSet<&str> = inbox_ids.iter().map(String::as_str).collect();
    let new_ids = inbox_ids.iter().filter(|id| !cached_ids.contains(*id)).cloned().collect();
    let mut gone_ids: Vec<String> = cached_ids.iter().filter(|id| !inbox_set.contains(id.as_str())).cloned().collect();
    gone_ids.sort();
    let unread_ids = unread_list.iter().filter(|id| inbox_set.contains(id.as_str())).cloned().collect();
    InboxDiff { new_ids, gone_ids, unread_ids }
}

/// Lists the latest `INBOX_MAX` message ids in `in:inbox` (newest first).
pub fn list_inbox_ids(exe: &Path, stop: &AtomicBool) -> Result<Vec<String>, MailError> {
    if stop.load(Ordering::Relaxed) {
        return Ok(Vec::new());
    }
    let json = run_gws(exe, "messages.list", &args_list_inbox(INBOX_MAX))?;
    let pairs = parse_message_list(&json).ok_or(MailError::Failed)?;
    Ok(pairs.into_iter().map(|(id, _)| id).collect())
}

/// Lists the latest `INBOX_MAX` unread message ids in `in:inbox`.
pub fn list_unread_ids(exe: &Path, stop: &AtomicBool) -> Result<Vec<String>, MailError> {
    if stop.load(Ordering::Relaxed) {
        return Ok(Vec::new());
    }
    let json = run_gws(exe, "messages.list.unread", &args_list_unread(INBOX_MAX))?;
    let pairs = parse_message_list(&json).ok_or(MailError::Failed)?;
    Ok(pairs.into_iter().map(|(id, _)| id).collect())
}

/// Fetches full message details only for `ids`, preserving their order.
pub fn fetch_messages_by_id(exe: &Path, ids: &[String], stop: &AtomicBool) -> Result<Vec<MailMessage>, MailError> {
    if ids.is_empty() || stop.load(Ordering::Relaxed) {
        return Ok(Vec::new());
    }

    let total = ids.len();
    let results: Arc<Mutex<Vec<Option<MailMessage>>>> = Arc::new(Mutex::new(vec![None; total]));
    let next = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let first_err: Arc<Mutex<Option<MailError>>> = Arc::new(Mutex::new(None));
    let workers = FETCH_WORKERS.min(total);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            let results = Arc::clone(&results);
            let next = Arc::clone(&next);
            let first_err = Arc::clone(&first_err);
            scope.spawn(move || {
                loop {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let idx = next.fetch_add(1, Ordering::Relaxed);
                    if idx >= total {
                        return;
                    }
                    let id = &ids[idx];
                    match run_gws(exe, "messages.get", &args_get_message(id)) {
                        Ok(json) => {
                            if let Some(msg) = parse_message(&json) {
                                results.lock().unwrap_or_else(|e| e.into_inner())[idx] = Some(msg);
                            }
                        }
                        Err(err) => {
                            let mut slot = first_err.lock().unwrap_or_else(|e| e.into_inner());
                            if slot.is_none() {
                                *slot = Some(err);
                            }
                            if err == MailError::NotSignedIn {
                                return;
                            }
                        }
                    }
                }
            });
        }
    });

    if stop.load(Ordering::Relaxed) {
        return Ok(Vec::new());
    }
    let out: Vec<MailMessage> = results
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter_mut()
        .filter_map(Option::take)
        .collect();
    if out.is_empty()
        && let Some(err) = *first_err.lock().unwrap_or_else(|e| e.into_inner())
    {
        return Err(err);
    }
    Ok(out)
}

/// Resolves an invitation's ICS UID (fetching the `.ics` attachment if needed).
fn resolve_ics_uid(exe: &Path, msg_id: &str, ics_uid: Option<&str>, att_id: Option<&str>) -> Result<Option<String>, MailError> {
    if let Some(uid) = ics_uid.filter(|s| !s.is_empty()) {
        return Ok(Some(uid.to_string()));
    }
    let Some(att_id) = att_id.filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let json = run_gws(exe, "attachments.get", &args_get_attachment(msg_id, att_id))?;
    let Some(bytes) = parse_attachment_data(&json) else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&bytes);
    Ok(extract_ics_uid(&text))
}

/// Looks up the calendar event and current RSVP status for an invitation message.
pub fn lookup_invite(
    exe: &Path,
    msg_id: &str,
    ics_uid: Option<&str>,
    att_id: Option<&str>,
) -> Option<(Option<String>, Option<String>, Option<RsvpStatus>)> {
    let uid = resolve_ics_uid(exe, msg_id, ics_uid, att_id).ok()??;
    let json = run_gws(exe, "calendar.events.list", &args_find_event(&uid)).ok()?;
    let (event_id, response, _) = parse_calendar_event(&json)?;
    Some((Some(uid), Some(event_id), response))
}

/// Archives `msg_id` by removing the `INBOX` label.
pub fn archive_message(exe: &Path, msg_id: &str) -> Result<(), MailError> {
    run_gws(exe, "messages.modify", &args_archive(msg_id)).map(|_| ())
}

/// Moves `msg_id` to Trash.
pub fn trash_message(exe: &Path, msg_id: &str) -> Result<(), MailError> {
    run_gws(exe, "messages.trash", &args_trash(msg_id)).map(|_| ())
}

/// Sends an RSVP answer for a calendar invitation, returning the matched Google
/// Calendar event id on success.
pub fn send_rsvp(
    exe: &Path,
    msg_id: &str,
    ics_uid: Option<&str>,
    att_id: Option<&str>,
    status: RsvpStatus,
) -> Result<Option<String>, MailError> {
    let uid = resolve_ics_uid(exe, msg_id, ics_uid, att_id)?.ok_or(MailError::Failed)?;
    let list_json = run_gws(exe, "calendar.events.list", &args_find_event(&uid))?;
    let (event_id, _, event) = parse_calendar_event(&list_json).ok_or(MailError::Failed)?;
    let body = build_rsvp_patch_body(&event, status).ok_or(MailError::Failed)?;
    run_gws(exe, "calendar.events.patch", &args_patch_rsvp(&event_id, &body))?;
    Ok(Some(event_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stuck_program_is_ended_and_a_quick_one_gives_its_output() {
        let run = |args: &[&str], limit| {
            output_within(Command::new("cmd.exe").args(args).creation_flags(CREATE_NO_WINDOW.0), limit).unwrap()
        };
        let quick = run(&["/c", "echo hello"], Duration::from_secs(20)).expect("finished in time");
        assert!(quick.status.success());
        assert_eq!(String::from_utf8_lossy(&quick.stdout).trim(), "hello");
        let started = std::time::Instant::now();
        let mut ping = Command::new("ping.exe");
        ping.args(["-n", "30", "127.0.0.1"]).creation_flags(CREATE_NO_WINDOW.0);
        assert!(output_within(&mut ping, Duration::from_millis(200)).unwrap().is_none());
        assert!(started.elapsed() < Duration::from_secs(15));
    }
    use std::collections::HashSet;

    #[test]
    fn find_gws_prefers_configured_path_then_direct_exe_then_npm_shim_dir() {
        let mut files: HashSet<PathBuf> = HashSet::new();
        let npm_dir = PathBuf::from(r"C:\tools\fnm");
        let npm_exe = npm_dir.join("node_modules").join("@googleworkspace").join("cli").join("bin").join("gws.exe");
        files.insert(npm_dir.join("gws.cmd"));
        files.insert(npm_exe.clone());

        let exists = |p: &Path| files.contains(p);
        assert_eq!(find_gws_in(None, &[PathBuf::from(r"C:\empty"), npm_dir.clone()], exists), Some(npm_exe.clone()));

        // Direct gws.exe earlier on PATH wins over a later npm shim.
        let direct_dir = PathBuf::from(r"C:\bin");
        let direct_exe = direct_dir.join("gws.exe");
        files.insert(direct_exe.clone());
        let exists = |p: &Path| files.contains(p);
        assert_eq!(find_gws_in(None, &[direct_dir.clone(), npm_dir.clone()], exists), Some(direct_exe.clone()));

        // Explicit config path wins even if PATH has another binary.
        let custom = PathBuf::from(r"D:\custom\gws.exe");
        files.insert(custom.clone());
        let exists = |p: &Path| files.contains(p);
        assert_eq!(find_gws_in(Some(r" D:\custom\gws.exe "), &[direct_dir.clone()], exists), Some(custom));

        // Explicit config path that does not exist returns None rather than falling back.
        assert_eq!(find_gws_in(Some(r"D:\missing\gws.exe"), &[direct_dir], exists), None);
    }

    #[test]
    fn gws_argument_lists_match_expected_shapes() {
        let list = args_list_inbox(20);
        assert_eq!(&list[..5], ["gmail", "users", "messages", "list", "--params"]);
        let p: Value = serde_json::from_str(&list[5]).unwrap();
        assert_eq!(p, json!({"userId": "me", "q": "in:inbox", "maxResults": 20}));
        assert_eq!(&list[6..], ["--format", "json"]);

        let unread = args_list_unread(20);
        assert_eq!(&unread[..5], ["gmail", "users", "messages", "list", "--params"]);
        assert_eq!(serde_json::from_str::<Value>(&unread[5]).unwrap(), json!({"userId": "me", "q": "in:inbox is:unread", "maxResults": 20}));

        let get = args_get_message("m123");
        assert_eq!(&get[..5], ["gmail", "users", "messages", "get", "--params"]);
        assert_eq!(serde_json::from_str::<Value>(&get[5]).unwrap(), json!({"userId": "me", "id": "m123", "format": "full"}));

        let att = args_get_attachment("m123", "a456");
        assert_eq!(&att[..6], ["gmail", "users", "messages", "attachments", "get", "--params"]);
        assert_eq!(serde_json::from_str::<Value>(&att[6]).unwrap(), json!({"userId": "me", "messageId": "m123", "id": "a456"}));

        let arch = args_archive("m123");
        assert_eq!(&arch[..5], ["gmail", "users", "messages", "modify", "--params"]);
        assert_eq!(serde_json::from_str::<Value>(&arch[5]).unwrap(), json!({"userId": "me", "id": "m123"}));
        assert_eq!(arch[6], "--json");
        assert_eq!(serde_json::from_str::<Value>(&arch[7]).unwrap(), json!({"removeLabelIds": ["INBOX"]}));

        let trash = args_trash("m123");
        assert_eq!(&trash[..5], ["gmail", "users", "messages", "trash", "--params"]);
        assert_eq!(serde_json::from_str::<Value>(&trash[5]).unwrap(), json!({"userId": "me", "id": "m123"}));

        let find = args_find_event("uid@example.com");
        assert_eq!(&find[..4], ["calendar", "events", "list", "--params"]);
        assert_eq!(serde_json::from_str::<Value>(&find[4]).unwrap(), json!({"calendarId": "primary", "iCalUID": "uid@example.com"}));

        let patch = args_patch_rsvp("ev9", r#"{"attendees":[]}"#);
        assert_eq!(&patch[..4], ["calendar", "events", "patch", "--params"]);
        assert_eq!(serde_json::from_str::<Value>(&patch[4]).unwrap(), json!({"calendarId": "primary", "eventId": "ev9", "sendUpdates": "all"}));
        assert_eq!(&patch[5..7], ["--json", r#"{"attendees":[]}"#]);
    }

    #[test]
    fn diff_inbox_finds_new_gone_and_unread_ids() {
        let cached: HashSet<String> = ["a", "b", "c"].into_iter().map(String::from).collect();
        let inbox: Vec<String> = ["d", "b", "a"].into_iter().map(String::from).collect();
        let unread: Vec<String> = ["d", "a", "outside"].into_iter().map(String::from).collect();

        let diff = diff_inbox(&cached, &inbox, &unread);
        assert_eq!(diff.new_ids, ["d"]);
        assert_eq!(diff.gone_ids, ["c"]);
        assert_eq!(diff.unread_ids, ["d", "a"].into_iter().map(String::from).collect());

        // Unchanged inbox: nothing new, nothing gone.
        let same_cached: HashSet<String> = inbox.iter().cloned().collect();
        let unchanged = diff_inbox(&same_cached, &inbox, &[]);
        assert!(unchanged.new_ids.is_empty());
        assert!(unchanged.gone_ids.is_empty());
        assert!(unchanged.unread_ids.is_empty());
    }

    #[test]
    fn auth_errors_are_separated_from_network_errors() {
        let auth_json = r#"{"error":{"code":401,"message":"No credentials found. Run `gws auth login`","reason":"authError"}}"#;
        assert_eq!(classify_gws_error(Some(2), auth_json, ""), MailError::NotSignedIn);
        assert_eq!(classify_gws_error(Some(2), "", "error[auth]: token has been expired or revoked"), MailError::NotSignedIn);
        assert_eq!(classify_gws_error(Some(1), "", "network timeout"), MailError::Failed);
    }
}
