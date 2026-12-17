//! Gemini v1beta transcription client and dual-channel speaker attribution,
//! ported from Buddy's `transcriber.py`.
//!
//! Uses `https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent`
//! with `diarization` and `wordTimestamp` on, and the API key from the
//! `GEMINI_API_KEY` environment variable only.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use windows::Foundation::{AsyncStatus, IAsyncOperationWithProgress, Uri};
use windows::Storage::Streams::UnicodeEncoding;
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows::Web::Http::Filters::{
    HttpBaseProtocolFilter, HttpCacheReadBehavior, HttpCacheWriteBehavior, HttpCookieUsageBehavior,
};
use windows::Web::Http::{HttpClient, HttpMethod, HttpProgress, HttpRequestMessage, HttpResponseMessage, HttpStringContent};
use windows::core::HSTRING;

use crate::log;

/// Per-request HTTP timeout (ms), matching Buddy's `GEMINI_HTTP_TIMEOUT_MS`.
const GEMINI_HTTP_TIMEOUT_MS: u32 = 120_000;
const LOOPBACK_RMS_THRESHOLD: f64 = 0.003;

/// Reads the Gemini key solely from the `GEMINI_API_KEY` environment variable.
pub fn api_key() -> Option<String> {
    std::env::var("GEMINI_API_KEY")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Builds the v1beta endpoint URL for `model`.
pub fn endpoint_url(model: &str) -> String {
    let clean = model.trim().trim_start_matches("models/");
    let encoded = crate::net::url_encode(clean);
    format!("https://generativelanguage.googleapis.com/v1beta/models/{encoded}:generateContent")
}

/// Pure base64 encoder (RFC 4648 standard alphabet) for WAV inline audio.
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((triple >> 6) & 0x3F) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(triple & 0x3F) as usize] as char } else { '=' });
    }
    out
}

/// Builds the Gemini v1beta JSON request body for dual-channel WAV diarization.
/// Word times are needed to tell "Me" from "Others": without them every turn is
/// compared over the whole window and goes to its louder channel.
pub fn build_request_body(wav_bytes: &[u8]) -> String {
    let payload = json!({
        "contents": [
            {
                "parts": [
                    {
                        "inlineData": {
                            "mimeType": "audio/wav",
                            "data": base64_encode(wav_bytes)
                        }
                    }
                ]
            }
        ],
        "generationConfig": {
            "audioTranscriptionConfig": {
                "diarization": true,
                "wordTimestamp": true
            }
        }
    });
    payload.to_string()
}

/// One diarized segment parsed from Gemini's response parts.
#[derive(Clone, Debug, PartialEq)]
struct ParsedSegment {
    text: String,
    spk_label: String,
    start_sec: Option<f64>,
    end_sec: Option<f64>,
}

fn parse_offset_sec(v: &Value) -> Option<f64> {
    let s = v.as_str()?.trim();
    s.strip_suffix('s').unwrap_or(s).parse::<f64>().ok()
}

fn channel_rms(pcm: &[[f32; 2]], ch: usize) -> f64 {
    if pcm.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = pcm.iter().map(|s| f64::from(s[ch]) * f64::from(s[ch])).sum();
    (sum_sq / pcm.len() as f64).sqrt()
}

/// Parses a Gemini v1beta `generateContent` response JSON and attributes turns
/// to `"Me"`, `"Others"`, `"Others (spk:N)"`, or `"Speaker N"` using the stereo
/// PCM buffer (Channel 0 = Mic, Channel 1 = Loopback), matching Buddy's
/// `_attribute_segments` and fallback logic.
pub fn parse_and_attribute_response(response_json: &str, stereo_pcm: &[[f32; 2]], sample_rate: u32) -> String {
    let Ok(root) = serde_json::from_str::<Value>(response_json) else {
        return String::new();
    };
    let mut segments = Vec::new();
    let mut fallback_texts = Vec::new();

    if let Some(candidates) = root.get("candidates").and_then(Value::as_array) {
        for cand in candidates {
            let Some(parts) = cand
                .get("content")
                .and_then(|c| c.get("parts"))
                .and_then(Value::as_array)
            else {
                continue;
            };
            for part in parts {
                let p_text = part.get("text").and_then(Value::as_str);
                let at = part
                    .get("audioTranscription")
                    .or_else(|| part.get("audio_transcription"));
                let at_text = at.and_then(|a| a.get("text")).and_then(Value::as_str);
                let text = p_text.or(at_text).unwrap_or("").trim();
                if text.is_empty() {
                    continue;
                }
                if let Some(pt) = p_text {
                    let pt = pt.trim();
                    if !pt.is_empty() {
                        fallback_texts.push(pt.to_string());
                    }
                }
                let spk_label = at
                    .and_then(|a| a.get("speakerLabel").or_else(|| a.get("speaker_label")))
                    .and_then(Value::as_str)
                    .unwrap_or("spk:0")
                    .to_string();
                let words = at.and_then(|a| a.get("words")).and_then(Value::as_array);
                let (start_sec, end_sec) = match words.filter(|w| !w.is_empty()) {
                    Some(w) => {
                        let first = w.first().and_then(|x| x.get("startOffset").or_else(|| x.get("start_offset"))).and_then(parse_offset_sec);
                        let last = w.last().and_then(|x| x.get("endOffset").or_else(|| x.get("end_offset"))).and_then(parse_offset_sec);
                        (first, last)
                    }
                    None => (None, None),
                };
                segments.push(ParsedSegment {
                    text: text.to_string(),
                    spk_label,
                    start_sec,
                    end_sec,
                });
            }
        }
    }

    if !segments.is_empty() {
        return attribute_segments(&segments, stereo_pcm, sample_rate);
    }

    // Fallback: plain response text when no structured parts were extracted.
    let joined = fallback_texts.join(" ").trim().to_string();
    if joined.is_empty() {
        return String::new();
    }
    if joined.starts_with("Me:") || joined.starts_with("Others:") || joined.starts_with("Speaker ") || stereo_pcm.is_empty() {
        return joined;
    }
    let mic_rms = channel_rms(stereo_pcm, 0);
    let loop_rms = channel_rms(stereo_pcm, 1);
    if loop_rms > mic_rms * 1.2 {
        format!("Others: {joined}")
    } else if mic_rms > loop_rms * 1.2 {
        format!("Me: {joined}")
    } else {
        joined
    }
}

fn attribute_segments(segments: &[ParsedSegment], stereo_pcm: &[[f32; 2]], sample_rate: u32) -> String {
    if stereo_pcm.is_empty() || sample_rate == 0 {
        return segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join("\n");
    }

    let total_mic_rms = channel_rms(stereo_pcm, 0);
    let total_loop_rms = channel_rms(stereo_pcm, 1);
    let has_loopback = total_loop_rms >= LOOPBACK_RMS_THRESHOLD;

    let mut annotated: Vec<(bool, &str, &str)> = Vec::with_capacity(segments.len());
    let mut remote_labels: BTreeSet<&str> = BTreeSet::new();

    for seg in segments {
        let is_remote = if !has_loopback {
            false
        } else {
            let slice = match (seg.start_sec, seg.end_sec) {
                (Some(s), Some(e)) => {
                    let s_idx = (s.max(0.0) * f64::from(sample_rate)) as usize;
                    let e_idx = ((e.max(0.0) * f64::from(sample_rate)) as usize).min(stereo_pcm.len());
                    if e_idx > s_idx && s_idx < stereo_pcm.len() {
                        &stereo_pcm[s_idx..e_idx]
                    } else {
                        stereo_pcm
                    }
                }
                _ => stereo_pcm,
            };
            let mic_rms = channel_rms(slice, 0);
            let loop_rms = channel_rms(slice, 1);
            if loop_rms > mic_rms * 1.1 {
                true
            } else if mic_rms > loop_rms * 1.1 {
                false
            } else {
                total_loop_rms > total_mic_rms
            }
        };
        if is_remote {
            remote_labels.insert(seg.spk_label.as_str());
        }
        annotated.push((is_remote, seg.spk_label.as_str(), seg.text.as_str()));
    }

    let multiple_remote = remote_labels.len() > 1;
    let all_labels: Vec<&str> = {
        let set: BTreeSet<&str> = annotated.iter().map(|a| a.1).collect();
        set.into_iter().collect()
    };
    let multiple_room = all_labels.len() > 1 && !has_loopback;

    let mut lines = Vec::new();
    let mut current_speaker: Option<String> = None;
    let mut current_texts: Vec<&str> = Vec::new();

    for (is_remote, spk_label, text) in annotated {
        let speaker = if !has_loopback {
            if multiple_room {
                let idx = all_labels.iter().position(|&l| l == spk_label).unwrap_or(0) + 1;
                format!("Speaker {idx}")
            } else {
                "Me".to_string()
            }
        } else if is_remote {
            if multiple_remote {
                format!("Others ({spk_label})")
            } else {
                "Others".to_string()
            }
        } else {
            "Me".to_string()
        };

        if current_speaker.as_deref() != Some(speaker.as_str()) {
            if let Some(prev) = current_speaker.take()
                && !current_texts.is_empty()
            {
                lines.push(format!("{prev}: {}", current_texts.join(" ")));
            }
            current_speaker = Some(speaker);
            current_texts.clear();
            current_texts.push(text);
        } else {
            current_texts.push(text);
        }
    }
    if let Some(prev) = current_speaker
        && !current_texts.is_empty()
    {
        lines.push(format!("{prev}: {}", current_texts.join(" ")));
    }

    lines.join("\n")
}

/// Sends a stereo WAV buffer to Gemini v1beta and returns the attributed transcript text.
/// Never logs keys, audio, or transcript text.
pub fn transcribe_wav(
    api_key: &str,
    model: &str,
    wav_bytes: &[u8],
    stereo_pcm: &[[f32; 2]],
    sample_rate: u32,
) -> Result<String, &'static str> {
    if wav_bytes.is_empty() {
        return Ok(String::new());
    }
    let body = build_request_body(wav_bytes);
    let url = endpoint_url(model);
    let response = post_json(&url, api_key, &body)?;
    Ok(parse_and_attribute_response(&response, stereo_pcm, sample_rate))
}

fn post_json(url: &str, api_key: &str, body: &str) -> Result<String, &'static str> {
    const ERR_FAILED: &str = k!("Gemini transcription request failed.");
    let filter = HttpBaseProtocolFilter::new().map_err(|_| ERR_FAILED)?;
    let _ = filter.SetAllowUI(false);
    let _ = filter.SetAutomaticDecompression(false);
    let _ = filter.SetCookieUsageBehavior(HttpCookieUsageBehavior::NoCookies);
    if let Ok(cache) = filter.CacheControl() {
        let _ = cache.SetReadBehavior(HttpCacheReadBehavior::NoCache);
        let _ = cache.SetWriteBehavior(HttpCacheWriteBehavior::NoCache);
    }
    let client = HttpClient::Create(&filter).map_err(|_| ERR_FAILED)?;
    let method = HttpMethod::Post().map_err(|_| ERR_FAILED)?;
    let uri = Uri::CreateUri(&HSTRING::from(url)).map_err(|_| ERR_FAILED)?;
    let req = HttpRequestMessage::Create(&method, &uri).map_err(|_| ERR_FAILED)?;
    let headers = req.Headers().map_err(|_| ERR_FAILED)?;
    headers
        .TryAppendWithoutValidation(&HSTRING::from("x-goog-api-key"), &HSTRING::from(api_key))
        .map_err(|_| ERR_FAILED)?;
    let content = HttpStringContent::CreateFromStringWithEncodingAndMediaType(
        &HSTRING::from(body),
        UnicodeEncoding::Utf8,
        &HSTRING::from("application/json"),
    )
    .map_err(|_| ERR_FAILED)?;
    req.SetContent(&content).map_err(|_| ERR_FAILED)?;

    let op = client.SendRequestAsync(&req).map_err(|_| ERR_FAILED)?;
    let resp = wait_with_timeout(&op, GEMINI_HTTP_TIMEOUT_MS)?;
    let status = resp.StatusCode().map(|s| s.0).unwrap_or(0);
    if !resp.IsSuccessStatusCode().unwrap_or(false) {
        log::debug(&format!("listen: gemini returned HTTP {status}"));
        return Err(if status == 401 || status == 403 {
            k!("Gemini rejected the API key.")
        } else {
            ERR_FAILED
        });
    }
    let resp_content = resp.Content().map_err(|_| ERR_FAILED)?;
    let text = resp_content
        .ReadAsStringAsync()
        .map_err(|_| ERR_FAILED)?
        .join()
        .map_err(|_| ERR_FAILED)?;
    Ok(text.to_string_lossy())
}

fn wait_with_timeout(
    op: &IAsyncOperationWithProgress<HttpResponseMessage, HttpProgress>,
    timeout_ms: u32,
) -> Result<HttpResponseMessage, &'static str> {
    const ERR_FAILED: &str = k!("Gemini transcription request failed.");
    let ev = unsafe { CreateEventW(None, true, false, None) }.map_err(|_| ERR_FAILED)?;
    let raw = ev.0 as isize;
    let handler = windows::Foundation::AsyncOperationWithProgressCompletedHandler::new(move |_, _| {
        unsafe {
            let _ = SetEvent(windows::Win32::Foundation::HANDLE(raw as *mut _));
        }
        Ok(())
    });
    if op.SetCompleted(&handler).is_err() {
        unsafe {
            let _ = CloseHandle(ev);
        }
        return Err(ERR_FAILED);
    }
    let waited = unsafe { WaitForSingleObject(ev, timeout_ms) };
    unsafe {
        let _ = CloseHandle(ev);
    }
    if waited != WAIT_OBJECT_0 {
        let _ = op.Cancel();
        log::debug("listen: gemini request timed out");
        return Err(k!("Gemini transcription timed out."));
    }
    if op.Status().ok() != Some(AsyncStatus::Completed) {
        log::debug("listen: gemini request did not complete");
        return Err(ERR_FAILED);
    }
    op.GetResults().map_err(|_| {
        log::debug("listen: gemini request failed");
        ERR_FAILED
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    #[test]
    fn base64_encodes_empty_and_padded_inputs() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn gemini_request_asks_for_speakers_and_word_times_on_v1beta() {
        assert_eq!(
            endpoint_url("gemini-transcribe-1"),
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-transcribe-1:generateContent"
        );
        let body: Value = serde_json::from_str(&build_request_body(b"RIFF")).unwrap();
        assert_eq!(body["contents"][0]["parts"][0]["inlineData"]["mimeType"], "audio/wav");
        assert_eq!(body["contents"][0]["parts"][0]["inlineData"]["data"], base64_encode(b"RIFF"));
        assert_eq!(body["generationConfig"]["audioTranscriptionConfig"]["diarization"], true);
        assert_eq!(body["generationConfig"]["audioTranscriptionConfig"]["wordTimestamp"], true);
    }

    fn tone(seconds: usize, sr: u32) -> Vec<f32> {
        let n = seconds * sr as usize;
        (0..n).map(|i| (2.0 * PI * 440.0 * i as f32 / sr as f32).sin() * 0.5).collect()
    }

    #[test]
    fn dual_channel_attribution_labels_mic_as_me_and_loopback_as_others() {
        let sr = 16_000u32;
        let t = tone(2, sr);
        let mut pcm = vec![[0.0f32; 2]; 4 * sr as usize];
        for i in 0..t.len() {
            pcm[i][0] = t[i];
            pcm[2 * sr as usize + i][1] = t[i];
        }
        let resp = json!({
            "candidates": [{
                "content": {
                    "parts": [
                        {
                            "audioTranscription": {
                                "speakerLabel": "spk:0",
                                "text": "Can you hear me?",
                                "words": [
                                    {"word": "Can", "startOffset": "0.0s", "endOffset": "0.5s"},
                                    {"word": "me?", "startOffset": "0.6s", "endOffset": "1.8s"}
                                ]
                            }
                        },
                        {
                            "audioTranscription": {
                                "speakerLabel": "spk:1",
                                "text": "Yes, loud and clear.",
                                "words": [
                                    {"word": "Yes,", "startOffset": "2.0s", "endOffset": "2.5s"},
                                    {"word": "clear.", "startOffset": "2.6s", "endOffset": "3.8s"}
                                ]
                            }
                        }
                    ]
                }
            }]
        })
        .to_string();
        assert_eq!(
            parse_and_attribute_response(&resp, &pcm, sr),
            "Me: Can you hear me?\nOthers: Yes, loud and clear."
        );
    }

    #[test]
    fn multiple_remote_speakers_keep_their_speaker_tags() {
        let sr = 16_000u32;
        let mut pcm = vec![[0.0f32; 2]; 6 * sr as usize];
        for (i, s) in tone(2, sr).into_iter().enumerate() {
            pcm[i][0] = s;
        }
        for (i, s) in tone(4, sr).into_iter().enumerate() {
            pcm[2 * sr as usize + i][1] = s;
        }
        let resp = json!({
            "candidates": [{
                "content": {
                    "parts": [
                        {"audioTranscription": {"speakerLabel": "spk:0", "text": "Ready.", "words": [{"startOffset": "0.0s", "endOffset": "1.8s"}]}},
                        {"audioTranscription": {"speakerLabel": "spk:1", "text": "Sounds good.", "words": [{"startOffset": "2.0s", "endOffset": "3.5s"}]}},
                        {"audioTranscription": {"speakerLabel": "spk:2", "text": "One question.", "words": [{"startOffset": "4.0s", "endOffset": "5.5s"}]}}
                    ]
                }
            }]
        })
        .to_string();
        assert_eq!(
            parse_and_attribute_response(&resp, &pcm, sr),
            "Me: Ready.\nOthers (spk:1): Sounds good.\nOthers (spk:2): One question."
        );
    }

    #[test]
    fn room_conversation_without_loopback_uses_numbered_speakers() {
        let sr = 16_000u32;
        let pcm: Vec<[f32; 2]> = tone(4, sr).into_iter().map(|s| [s, 0.0]).collect();
        let resp = json!({
            "candidates": [{
                "content": {
                    "parts": [
                        {"audioTranscription": {"speakerLabel": "spk:0", "text": "Hello.", "words": [{"startOffset": "0.0s", "endOffset": "1.5s"}]}},
                        {"audioTranscription": {"speakerLabel": "spk:1", "text": "Hi there.", "words": [{"startOffset": "2.0s", "endOffset": "3.5s"}]}}
                    ]
                }
            }]
        })
        .to_string();
        assert_eq!(
            parse_and_attribute_response(&resp, &pcm, sr),
            "Speaker 1: Hello.\nSpeaker 2: Hi there."
        );
    }
}
