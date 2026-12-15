//! Daily Markdown transcript logs in `%USERPROFILE%\.pixelperch\transcripts\YYYY-MM-DD.md`,
//! formatted like Buddy's logs, with a folder size cap.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{Datelike, Local, Timelike};

/// Maximum combined size of daily transcript files before the oldest days are pruned (100 MB).
pub const FOLDER_SIZE_CAP_BYTES: u64 = 100 * 1024 * 1024;

/// Serializes appends from concurrent Gemini upload threads.
static APPEND_LOCK: Mutex<()> = Mutex::new(());

/// One parsed line from a daily Markdown transcript log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptLine {
    /// Timestamp from the block header, e.g. `"14:05:12"`.
    pub time: String,
    /// Speaker label when present (`"Me"`, `"Others"`, `"Others (spk:1)"`, `"Speaker 1"`),
    /// or empty for unlabelled lines.
    pub speaker: String,
    /// Spoken text without the speaker prefix.
    pub text: String,
}

/// Day file name for a calendar date (`YYYY-MM-DD.md`).
pub fn day_file_name(year: i32, month: u32, day: u32) -> String {
    format!("{year:04}-{month:02}-{day:02}.md")
}

/// Today's local date as `(year, month, day)`.
pub fn today_ymd() -> (i32, u32, u32) {
    let now = Local::now();
    (now.year(), now.month(), now.day())
}

/// Today's file name (`YYYY-MM-DD.md`).
pub fn today_file_name() -> String {
    let (y, m, d) = today_ymd();
    day_file_name(y, m, d)
}

/// `%USERPROFILE%\.pixelperch\transcripts`.
pub fn transcripts_dir() -> PathBuf {
    if let Ok(profile) = std::env::var("USERPROFILE")
        && !profile.trim().is_empty()
    {
        return PathBuf::from(profile).join(".pixelperch").join("transcripts");
    }
    crate::config::data_dir().join("transcripts")
}

/// Formats the title line written once at the top of a new daily file.
pub fn format_day_header(date_str: &str) -> String {
    format!("# PixelPerch Transcript Log - {date_str}\n")
}

/// Formats one timestamped Markdown entry in Buddy's format.
/// Returns `None` if `text` is blank after trimming.
pub fn format_markdown_entry(time_hms: &str, text: &str) -> Option<String> {
    let cleaned = text.trim();
    if cleaned.is_empty() {
        return None;
    }
    Some(format!("\n### [{time_hms}]\n{cleaned}\n"))
}

/// Returns true if `name` matches `YYYY-MM-DD.md`.
pub fn is_day_file(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 13
        && b[4] == b'-'
        && b[7] == b'-'
        && &b[10..] == b".md"
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

/// Pure size-cap calculation: given `(filename, size_bytes)` entries in the
/// transcripts folder, returns the oldest `YYYY-MM-DD.md` files to delete so
/// total size fits within `cap_bytes`. Non-day files and `keep_file` (today's
/// log) are never deleted.
pub fn files_to_prune(entries: &[(String, u64)], cap_bytes: u64, keep_file: &str) -> Vec<String> {
    let mut day_files: Vec<(&str, u64)> = entries
        .iter()
        .filter(|(name, _)| is_day_file(name))
        .map(|(name, sz)| (name.as_str(), *sz))
        .collect();
    day_files.sort_by(|a, b| a.0.cmp(b.0));

    let mut total: u64 = day_files.iter().map(|(_, sz)| *sz).sum();
    if total <= cap_bytes {
        return Vec::new();
    }

    let mut prune = Vec::new();
    for (name, sz) in day_files {
        if total <= cap_bytes {
            break;
        }
        if name == keep_file {
            continue;
        }
        prune.push(name.to_string());
        total = total.saturating_sub(sz);
    }
    prune
}

/// Parses speaker prefix (`Me:`, `Others:`, `Others (spk:1):`, `Speaker 1:`) off one line.
pub fn split_speaker_line(line: &str) -> (String, String) {
    let trimmed = line.trim();
    if let Some((prefix, rest)) = trimmed.split_once(": ") {
        let p = prefix.trim();
        let is_known = p == "Me"
            || p == "Others"
            || (p.starts_with("Others (") && p.ends_with(')'))
            || p.starts_with("Speaker ");
        if is_known && !rest.trim().is_empty() {
            return (p.to_string(), rest.trim().to_string());
        }
    }
    (String::new(), trimmed.to_string())
}

/// Parses a daily Markdown file into display lines.
pub fn parse_markdown_lines(content: &str) -> Vec<TranscriptLine> {
    let mut out = Vec::new();
    let mut current_time = String::new();
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("# ") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("### [")
            && let Some(end) = rest.find(']')
        {
            current_time = rest[..end].to_string();
            continue;
        }
        let (speaker, text) = split_speaker_line(line);
        if !text.is_empty() {
            out.push(TranscriptLine {
                time: current_time.clone(),
                speaker,
                text,
            });
        }
    }
    out
}

/// Appends transcribed text to today's Markdown file inside `dir` and enforces `cap_bytes`.
pub fn append_entry_to(dir: &Path, text: &str, cap_bytes: u64) -> io::Result<Option<PathBuf>> {
    let now = Local::now();
    let date_str = format!("{:04}-{:02}-{:02}", now.year(), now.month(), now.day());
    let time_hms = format!("{:02}:{:02}:{:02}", now.hour(), now.minute(), now.second());
    let Some(entry) = format_markdown_entry(&time_hms, text) else {
        return Ok(None);
    };
    let file_name = day_file_name(now.year(), now.month(), now.day());
    let path = dir.join(&file_name);

    let _guard = APPEND_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fs::create_dir_all(dir)?;
    let is_new = fs::metadata(&path).map(|m| m.len() == 0).unwrap_or(true);
    let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
    if is_new {
        file.write_all(format_day_header(&date_str).as_bytes())?;
    }
    file.write_all(entry.as_bytes())?;
    file.flush()?;
    drop(file);

    enforce_size_cap(dir, cap_bytes, &file_name);
    Ok(Some(path))
}

/// Deletes the oldest daily files in `dir` when their total exceeds `cap_bytes`.
pub fn enforce_size_cap(dir: &Path, cap_bytes: u64, keep_file: &str) {
    let Ok(read) = fs::read_dir(dir) else { return };
    let mut entries = Vec::new();
    for entry in read.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        if let Some(name) = entry.file_name().to_str() {
            entries.push((name.to_string(), meta.len()));
        }
    }
    for old in files_to_prune(&entries, cap_bytes, keep_file) {
        let _ = fs::remove_file(dir.join(old));
    }
}

/// Reads today's transcript lines from `dir` (empty when no file exists yet).
pub fn read_today_lines(dir: &Path) -> Vec<TranscriptLine> {
    let path = dir.join(today_file_name());
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };
    parse_markdown_lines(&content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_file_name_pads_month_and_day_to_two_digits() {
        assert_eq!(day_file_name(2026, 1, 5), "2026-01-05.md");
        assert_eq!(day_file_name(2026, 12, 31), "2026-12-31.md");
    }

    #[test]
    fn markdown_entry_uses_buddys_timestamp_heading_and_skips_blank_text() {
        assert_eq!(
            format_markdown_entry("09:15:30", "  Me: Hello there.\nOthers: Hi!  "),
            Some("\n### [09:15:30]\nMe: Hello there.\nOthers: Hi!\n".to_string())
        );
        assert_eq!(format_markdown_entry("09:15:30", "   \n\t "), None);
        assert_eq!(
            format_day_header("2026-05-01"),
            "# PixelPerch Transcript Log - 2026-05-01\n"
        );
    }

    #[test]
    fn size_cap_prunes_oldest_day_files_first_and_keeps_today_and_other_files() {
        let files = vec![
            ("2026-05-03.md".into(), 400),
            ("2026-05-01.md".into(), 400),
            ("notes.txt".into(), 9000),
            ("2026-05-02.md".into(), 400),
        ];
        // Total day files = 1200, cap = 700 -> oldest two (05-01, 05-02) must go to fit <= 700.
        assert_eq!(
            files_to_prune(&files, 700, "2026-05-03.md"),
            vec!["2026-05-01.md", "2026-05-02.md"]
        );
        // Under cap: nothing pruned.
        assert!(files_to_prune(&files, 1200, "2026-05-03.md").is_empty());
        // Today's file is never deleted even if it alone exceeds the cap.
        assert_eq!(
            files_to_prune(&[("2026-05-03.md".into(), 1000)], 500, "2026-05-03.md"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn markdown_parser_extracts_timestamps_speakers_and_lines() {
        let md = "\
# PixelPerch Transcript Log - 2026-05-01

### [10:02:15]
Me: Can you hear me?
Others: Yes, loud and clear.

### [10:05:00]
Others (spk:2): Let's move on.
";
        let lines = parse_markdown_lines(md);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], TranscriptLine { time: "10:02:15".into(), speaker: "Me".into(), text: "Can you hear me?".into() });
        assert_eq!(lines[1], TranscriptLine { time: "10:02:15".into(), speaker: "Others".into(), text: "Yes, loud and clear.".into() });
        assert_eq!(lines[2], TranscriptLine { time: "10:05:00".into(), speaker: "Others (spk:2)".into(), text: "Let's move on.".into() });
    }
}
