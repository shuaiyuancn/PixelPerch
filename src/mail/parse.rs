//! Pure parsing for Gmail and Google Calendar JSON from `gws`, RFC 5545 ICS
//! `UID` extraction, base64url decoding, and short date formatting.

use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, TimeZone};
use serde_json::Value;

use super::{InviteInfo, MailMessage, RsvpStatus};
use crate::net::url_encode;

/// Parses `gws gmail users messages list --format json` into `(id, threadId)` pairs.
pub fn parse_message_list(json: &str) -> Option<Vec<(String, String)>> {
    let v: Value = serde_json::from_str(json).ok()?;
    let obj = v.as_object()?;
    let Some(list) = obj.get("messages") else {
        // Gmail omits "messages" when the inbox is empty.
        return Some(Vec::new());
    };
    let arr = list.as_array()?;
    let out = arr
        .iter()
        .filter_map(|m| {
            let id = m.get("id")?.as_str()?.to_string();
            let thread_id = m.get("threadId").and_then(Value::as_str).unwrap_or(&id).to_string();
            Some((id, thread_id))
        })
        .collect();
    Some(out)
}

/// Parses `gws gmail users messages get --format json` (`format=full`).
pub fn parse_message(json: &str) -> Option<MailMessage> {
    let v: Value = serde_json::from_str(json).ok()?;
    let id = v.get("id")?.as_str()?.to_string();
    let thread_id = v.get("threadId").and_then(Value::as_str).unwrap_or(&id).to_string();
    let unread = v
        .get("labelIds")
        .and_then(Value::as_array)
        .is_some_and(|labels| labels.iter().any(|l| l.as_str() == Some("UNREAD")));

    let payload = v.get("payload");
    let headers = payload.and_then(|p| p.get("headers")).and_then(Value::as_array);
    let header = |want: &str| -> String {
        headers
            .and_then(|hs| {
                hs.iter().find_map(|h| {
                    let name = h.get("name")?.as_str()?;
                    name.eq_ignore_ascii_case(want).then(|| h.get("value").and_then(Value::as_str).unwrap_or("").to_string())
                })
            })
            .unwrap_or_default()
    };

    let from = clean_sender(&header("From"));
    let subject = header("Subject").trim().to_string();
    let date_ms = v
        .get("internalDate")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<i64>().ok())
        .or_else(|| chrono::DateTime::parse_from_rfc2822(header("Date").trim()).ok().map(|dt| dt.timestamp_millis()))
        .unwrap_or(0);

    let invite = payload.and_then(find_calendar_invite);

    Some(MailMessage { id, thread_id, from, subject, date_ms, unread, invite })
}

/// Extracts a readable sender name from a `From` header:
/// `"Alice Chen <alice@example.com>"` -> `"Alice Chen"`.
pub fn clean_sender(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    if let Some(lt) = s.find('<') {
        let before = s[..lt].trim().trim_matches('"').trim();
        if !before.is_empty() {
            return before.replace("\\\"", "\"");
        }
        if let Some(gt) = s[lt + 1..].find('>') {
            return s[lt + 1..lt + 1 + gt].trim().to_string();
        }
    }
    s.trim_matches('"').trim().to_string()
}

/// Walks a Gmail MIME `payload` tree to detect a `text/calendar` part or `.ics`
/// attachment and extract an inline ICS `UID` or external `attachmentId`.
fn find_calendar_invite(part: &Value) -> Option<InviteInfo> {
    let mut found = false;
    let mut best_uid: Option<String> = None;
    let mut best_att: Option<String> = None;
    walk_parts(part, &mut found, &mut best_uid, &mut best_att);
    found.then(|| InviteInfo {
        ics_uid: best_uid,
        ics_attachment_id: best_att,
        event_id: None,
        response: None,
        busy: false,
    })
}

fn is_calendar_part(part: &Value) -> bool {
    let mime = part
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim();
    if mime.eq_ignore_ascii_case("text/calendar") || mime.eq_ignore_ascii_case("application/ics") {
        return true;
    }
    let filename = part.get("filename").and_then(Value::as_str).unwrap_or("").trim();
    filename.len() > 4 && filename[filename.len() - 4..].eq_ignore_ascii_case(".ics")
}

fn walk_parts(part: &Value, found: &mut bool, best_uid: &mut Option<String>, best_att: &mut Option<String>) {
    if is_calendar_part(part) {
        *found = true;
        if let Some(body) = part.get("body") {
            if best_uid.is_none()
                && let Some(data) = body.get("data").and_then(Value::as_str)
                && let Some(bytes) = decode_base64url(data)
                && let Ok(text) = std::str::from_utf8(&bytes)
            {
                *best_uid = extract_ics_uid(text);
            }
            if best_att.is_none()
                && let Some(att) = body.get("attachmentId").and_then(Value::as_str).filter(|s| !s.is_empty())
            {
                *best_att = Some(att.to_string());
            }
        }
    }
    if let Some(parts) = part.get("parts").and_then(Value::as_array) {
        for sub in parts {
            walk_parts(sub, found, best_uid, best_att);
        }
    }
}

/// Parses `gws gmail users messages attachments get --format json` and decodes its base64url `data`.
pub fn parse_attachment_data(json: &str) -> Option<Vec<u8>> {
    let v: Value = serde_json::from_str(json).ok()?;
    let data = v.get("data")?.as_str()?;
    decode_base64url(data)
}

/// Decodes RFC 4648 base64url (and standard base64), with or without `=` padding.
pub fn decode_base64url(input: &str) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(input.len());
    for b in input.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        };
        vals.push(v);
    }
    let mut out = Vec::with_capacity(vals.len() * 3 / 4);
    let mut chunks = vals.chunks_exact(4);
    for c in chunks.by_ref() {
        out.push((c[0] << 2) | (c[1] >> 4));
        out.push((c[1] << 4) | (c[2] >> 2));
        out.push((c[2] << 6) | c[3]);
    }
    match chunks.remainder() {
        [] => {}
        [a, b] => out.push((a << 2) | (b >> 4)),
        [a, b, c] => {
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        }
        _ => return None,
    }
    Some(out)
}

/// Extracts the `VEVENT` `UID` from an iCalendar (`.ics`) payload, unfolding
/// RFC 5545 folded lines first.
pub fn extract_ics_uid(ics: &str) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in ics.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        match (line.strip_prefix([' ', '\t']), lines.last_mut()) {
            (Some(cont), Some(last)) => last.push_str(cont),
            _ => lines.push(line.to_string()),
        }
    }

    let mut stack: Vec<String> = Vec::new();
    let mut fallback: Option<String> = None;
    for line in &lines {
        let trimmed = line.trim_start_matches('\u{FEFF}');
        if let Some(comp) = trimmed.strip_prefix("BEGIN:").or_else(|| trimmed.strip_prefix("begin:")) {
            stack.push(comp.trim().to_ascii_uppercase());
            continue;
        }
        if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("BEGIN:") {
            stack.push(trimmed[6..].trim().to_ascii_uppercase());
            continue;
        }
        if trimmed.len() >= 4 && trimmed[..4].eq_ignore_ascii_case("END:") {
            stack.pop();
            continue;
        }
        if let Some(uid) = parse_uid_prop(trimmed) {
            if stack.last().is_some_and(|c| c == "VEVENT") {
                return Some(uid);
            }
            if fallback.is_none() {
                fallback = Some(uid);
            }
        }
    }
    fallback
}

fn parse_uid_prop(line: &str) -> Option<String> {
    let colon = line.find(':')?;
    let head = &line[..colon];
    let name = head.split(';').next()?.trim();
    if !name.eq_ignore_ascii_case("UID") {
        return None;
    }
    let val = line[colon + 1..].trim();
    (!val.is_empty()).then(|| val.to_string())
}

/// Parses `gws calendar events list --format json`, returning the event's id,
/// the current user's (`self: true`) RSVP status if present, and the event JSON.
pub fn parse_calendar_event(json: &str) -> Option<(String, Option<RsvpStatus>, Value)> {
    let v: Value = serde_json::from_str(json).ok()?;
    let items = v.get("items")?.as_array()?;
    let event = items
        .iter()
        .find(|e| e.get("status").and_then(Value::as_str) != Some("cancelled"))
        .or_else(|| items.first())?;
    let event_id = event.get("id")?.as_str()?.to_string();
    let response = event
        .get("attendees")
        .and_then(Value::as_array)
        .and_then(|atts| {
            atts.iter().find_map(|a| {
                (a.get("self").and_then(Value::as_bool) == Some(true))
                    .then(|| a.get("responseStatus").and_then(Value::as_str).and_then(RsvpStatus::from_api))
                    .flatten()
            })
        });
    Some((event_id, response, event.clone()))
}

/// Builds the JSON patch body for `calendar.events.patch`, keeping all other
/// attendees intact and updating only the `self: true` attendee's `responseStatus`.
pub fn build_rsvp_patch_body(event: &Value, status: RsvpStatus) -> Option<String> {
    let mut attendees = event.get("attendees")?.as_array()?.clone();
    let mut updated = false;
    for attendee in &mut attendees {
        if attendee.get("self").and_then(Value::as_bool) == Some(true)
            && let Some(obj) = attendee.as_object_mut()
        {
            obj.insert("responseStatus".to_string(), Value::String(status.as_api().to_string()));
            updated = true;
            break;
        }
    }
    if !updated {
        return None;
    }
    Some(serde_json::json!({ "attendees": attendees }).to_string())
}

/// Short date label for a message row: `"14:05"` today, `"Dec 14"` this year,
/// `"Dec 2025"` in an earlier year.
pub fn format_short_date(msg: NaiveDateTime, today: NaiveDate) -> String {
    let d = msg.date();
    if d == today {
        return msg.format("%H:%M").to_string();
    }
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mon = MONTHS[(d.month().saturating_sub(1) as usize).min(11)];
    if d.year() == today.year() {
        format!("{mon} {}", d.day())
    } else {
        format!("{mon} {}", d.year())
    }
}

/// Formats an epoch-ms timestamp in local time relative to today.
pub fn short_date_local(date_ms: i64) -> String {
    if date_ms <= 0 {
        return String::new();
    }
    let Some(dt) = Local.timestamp_millis_opt(date_ms).single() else {
        return String::new();
    };
    format_short_date(dt.naive_local(), Local::now().date_naive())
}

/// Gmail web URL for opening a thread in the default browser.
pub fn gmail_thread_url(thread_id: &str) -> String {
    format!("https://mail.google.com/mail/u/0/#inbox/{}", url_encode(thread_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveTime;

    #[test]
    fn inbox_list_parses_ids_and_handles_empty_inbox() {
        let json = r#"{"messages":[{"id":"m1","threadId":"t1"},{"id":"m2","threadId":"t2"}],"resultSizeEstimate":2}"#;
        assert_eq!(parse_message_list(json), Some(vec![("m1".into(), "t1".into()), ("m2".into(), "t2".into())]));
        assert_eq!(parse_message_list(r#"{"resultSizeEstimate":0}"#), Some(vec![]));
        assert_eq!(parse_message_list("not json"), None);
    }

    #[test]
    fn full_message_parses_headers_unread_and_inline_calendar_invite() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:abc-123@example.com\r\nSUMMARY:Design sync\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        // Encode ics in base64url without padding.
        let b64 = encode_b64url(ics.as_bytes());
        let json = serde_json::json!({
            "id": "msg42",
            "threadId": "thr42",
            "labelIds": ["INBOX", "UNREAD"],
            "internalDate": "1734270000000",
            "payload": {
                "mimeType": "multipart/mixed",
                "headers": [
                    {"name": "From", "value": "Maya Lin <maya@example.com>"},
                    {"name": "Subject", "value": "Invitation: Design sync"},
                    {"name": "Date", "value": "Sun, 15 Dec 2024 13:40:00 +0000"}
                ],
                "parts": [
                    {"mimeType": "text/plain", "body": {"data": ""}},
                    {"mimeType": "text/calendar; method=REQUEST", "body": {"data": b64}}
                ]
            }
        })
        .to_string();
        let msg = parse_message(&json).expect("parsed");
        assert_eq!((msg.id.as_str(), msg.thread_id.as_str()), ("msg42", "thr42"));
        assert_eq!(msg.from, "Maya Lin");
        assert_eq!(msg.subject, "Invitation: Design sync");
        assert!(msg.unread);
        let inv = msg.invite.expect("detected invite");
        assert_eq!(inv.ics_uid.as_deref(), Some("abc-123@example.com"));
        assert_eq!(inv.ics_attachment_id, None);
    }

    #[test]
    fn message_with_ics_attachment_only_records_attachment_id() {
        let json = serde_json::json!({
            "id": "msg99",
            "threadId": "thr99",
            "labelIds": ["INBOX"],
            "internalDate": "1734270000000",
            "payload": {
                "mimeType": "multipart/mixed",
                "headers": [
                    {"name": "From", "value": "\"Team, Ops\" <ops@example.com>"},
                    {"name": "Subject", "value": "Quarterly review"}
                ],
                "parts": [
                    {
                        "mimeType": "application/octet-stream",
                        "filename": "invite.ICS",
                        "body": {"attachmentId": "att-77"}
                    }
                ]
            }
        })
        .to_string();
        let msg = parse_message(&json).expect("parsed");
        assert!(!msg.unread);
        assert_eq!(msg.from, "Team, Ops");
        let inv = msg.invite.expect("ics attachment detected");
        assert_eq!(inv.ics_uid, None);
        assert_eq!(inv.ics_attachment_id.as_deref(), Some("att-77"));
    }

    #[test]
    fn normal_message_without_calendar_part_has_no_invite() {
        let json = serde_json::json!({
            "id": "m1",
            "threadId": "t1",
            "labelIds": ["INBOX"],
            "payload": {
                "mimeType": "text/plain",
                "headers": [{"name": "From", "value": "<alerts@example.com>"}, {"name": "Subject", "value": "Receipt"}]
            }
        })
        .to_string();
        let msg = parse_message(&json).unwrap();
        assert_eq!(msg.from, "alerts@example.com");
        assert!(msg.invite.is_none());
    }

    #[test]
    fn ics_uid_extraction_unfolds_folded_lines_and_ignores_valarm() {
        let ics = concat!(
            "BEGIN:VCALENDAR\r\n",
            "VERSION:2.0\r\n",
            "BEGIN:VEVENT\r\n",
            "BEGIN:VALARM\r\n",
            "UID:alarm-uid-should-be-ignored\r\n",
            "END:VALARM\r\n",
            "UID:very-long-event-id-\r\n",
            " 1234567890@google.com\r\n",
            "SUMMARY:Standup\r\n",
            "END:VEVENT\r\n",
            "END:VCALENDAR\r\n",
        );
        assert_eq!(extract_ics_uid(ics).as_deref(), Some("very-long-event-id-1234567890@google.com"));

        let with_param = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID;VALUE=TEXT:evt-9@example.org\nEND:VEVENT\nEND:VCALENDAR";
        assert_eq!(extract_ics_uid(with_param).as_deref(), Some("evt-9@example.org"));

        assert_eq!(extract_ics_uid("BEGIN:VCALENDAR\nEND:VCALENDAR"), None);
    }

    #[test]
    fn rsvp_patch_body_updates_only_self_attendee_and_preserves_others() {
        let event = serde_json::json!({
            "id": "ev42",
            "summary": "Design sync",
            "attendees": [
                {"email": "boss@example.com", "organizer": true, "responseStatus": "accepted"},
                {"email": "me@example.com", "self": true, "responseStatus": "needsAction", "displayName": "Me"},
                {"email": "peer@example.com", "optional": true, "responseStatus": "tentative"}
            ]
        });
        let body = build_rsvp_patch_body(&event, RsvpStatus::Accepted).expect("patch body");
        let parsed: Value = serde_json::from_str(&body).unwrap();
        let atts = parsed["attendees"].as_array().unwrap();
        assert_eq!(atts.len(), 3);
        assert_eq!(atts[0]["responseStatus"], "accepted");
        assert_eq!(atts[1]["email"], "me@example.com");
        assert_eq!(atts[1]["displayName"], "Me");
        assert_eq!(atts[1]["responseStatus"], "accepted");
        assert_eq!(atts[2]["responseStatus"], "tentative");

        let no_self = serde_json::json!({"id": "ev1", "attendees": [{"email": "a@example.com"}]});
        assert_eq!(build_rsvp_patch_body(&no_self, RsvpStatus::Declined), None);
    }

    #[test]
    fn calendar_event_list_reads_self_response_and_skips_cancelled() {
        let json = serde_json::json!({
            "items": [
                {"id": "ev-old", "status": "cancelled"},
                {
                    "id": "ev-live",
                    "status": "confirmed",
                    "attendees": [
                        {"email": "org@example.com", "responseStatus": "accepted"},
                        {"email": "me@example.com", "self": true, "responseStatus": "tentative"}
                    ]
                }
            ]
        })
        .to_string();
        let (id, resp, _) = parse_calendar_event(&json).unwrap();
        assert_eq!((id.as_str(), resp), ("ev-live", Some(RsvpStatus::Tentative)));
    }

    #[test]
    fn base64url_decodes_with_and_without_padding() {
        assert_eq!(decode_base64url("SGVsbG8gd29ybGQ").as_deref(), Some(b"Hello world".as_slice()));
        assert_eq!(decode_base64url("SGVsbG8gd29ybGQ=").as_deref(), Some(b"Hello world".as_slice()));
        assert_eq!(decode_base64url("PD8-Xw==").as_deref(), Some(b"<?>_".as_slice()));
        assert_eq!(decode_base64url("not!valid"), None);
    }

    #[test]
    fn short_dates_show_time_today_month_day_this_year_and_month_year_before() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        let at = |y, m, d, h, min| NaiveDateTime::new(NaiveDate::from_ymd_opt(y, m, d).unwrap(), NaiveTime::from_hms_opt(h, min, 0).unwrap());
        assert_eq!(format_short_date(at(2026, 12, 15, 9, 5), today), "09:05");
        assert_eq!(format_short_date(at(2026, 12, 3, 18, 0), today), "Dec 3");
        assert_eq!(format_short_date(at(2025, 11, 20, 12, 0), today), "Nov 2025");
    }

    #[test]
    fn message_debug_never_prints_sender_or_subject() {
        let m = MailMessage {
            id: "m1".into(),
            thread_id: "t1".into(),
            from: "Secret Person".into(),
            subject: "Confidential Deal".into(),
            date_ms: 0,
            unread: true,
            invite: Some(InviteInfo {
                ics_uid: Some("secret-uid@example.com".into()),
                ics_attachment_id: None,
                event_id: Some("ev-secret".into()),
                response: Some(RsvpStatus::Accepted),
                busy: false,
            }),
        };
        let s = format!("{m:?}");
        assert!(!s.contains("Secret Person") && !s.contains("Confidential Deal") && !s.contains("secret-uid") && !s.contains("ev-secret"), "{s}");
    }

    fn encode_b64url(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = String::new();
        for c in bytes.chunks(3) {
            let b0 = c[0];
            let b1 = *c.get(1).unwrap_or(&0);
            let b2 = *c.get(2).unwrap_or(&0);
            out.push(TABLE[(b0 >> 2) as usize] as char);
            out.push(TABLE[(((b0 & 3) << 4) | (b1 >> 4)) as usize] as char);
            if c.len() > 1 {
                out.push(TABLE[(((b1 & 0xf) << 2) | (b2 >> 6)) as usize] as char);
            }
            if c.len() > 2 {
                out.push(TABLE[(b2 & 0x3f) as usize] as char);
            }
        }
        out
    }
}
