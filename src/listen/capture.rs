//! WASAPI microphone and speaker-loopback capture running on one worker thread
//! from `net::spawn`, with automatic device following, standby stall recovery,
//! and bounded concurrent Gemini upload threads.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use chrono::Local;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
    DEVICE_STATE_ACTIVE, EDataFlow, IAudioCaptureClient, IAudioClient, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eCapture, eConsole,
    eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};
use windows::core::{GUID, PCWSTR};

use super::gemini;
use super::mixer;
use super::transcript;
use super::vad::{Segmenter, TARGET_SAMPLE_RATE};
use super::{AudioDevice, ListenEvent, ListenStatus, PauseMode, next_8am_tomorrow};
use crate::config::ListenCfg;
use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::net;

/// 500 ms shared-mode WASAPI capture buffer in 100-nanosecond units.
const CAPTURE_BUFFER_HNS: i64 = 5_000_000;
/// Worker loop cadence while actively capturing (ms).
const POLL_INTERVAL_MS: u32 = 50;
/// How often the worker checks whether the preferred/default audio device changed.
const DEVICE_CHECK_INTERVAL: Duration = Duration::from_secs(2);
/// Retry delay after a device open failure (no mic, unplugged, access denied).
const RETRY_INTERVAL: Duration = Duration::from_secs(4);
/// Maximum wall-clock gap between ticks before treating it as resume from standby.
const CAPTURE_STALL_SEC: f64 = 5.0;
/// Most audio per stream mixed in one 1-second step (drops stale catch-up backlog).
const MAX_STEP_SEC: usize = 5;
/// Maximum concurrent Gemini uploads in flight (matches Buddy).
const MAX_PENDING_UPLOADS: usize = 5;

const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const KSDATAFORMAT_SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

struct EventHandle(HANDLE);

unsafe impl Send for EventHandle {}
unsafe impl Sync for EventHandle {}

impl EventHandle {
    fn new() -> Option<Self> {
        let h = unsafe { CreateEventW(None, false, false, None) }.ok()?;
        if h.is_invalid() { None } else { Some(Self(h)) }
    }

    fn signal(&self) {
        unsafe {
            let _ = SetEvent(self.0);
        }
    }

    fn wait_ms(&self, ms: u32) -> bool {
        unsafe { WaitForSingleObject(self.0, ms) == WAIT_OBJECT_0 }
    }
}

impl Drop for EventHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

#[derive(Clone)]
struct SharedConfig {
    model: String,
    preferred_mic: String,
    preferred_speaker: String,
    pause: PauseMode,
}

struct Shared {
    quit: AtomicBool,
    cfg: Mutex<SharedConfig>,
    wake: EventHandle,
    pending_uploads: AtomicUsize,
}

fn lock_cfg(s: &Shared) -> std::sync::MutexGuard<'_, SharedConfig> {
    s.cfg.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Handle to the background capture worker. Dropping it stops capture promptly.
pub struct CaptureWorker {
    shared: Arc<Shared>,
}

impl CaptureWorker {
    pub fn start(cfg: &ListenCfg, pause: PauseMode, tx: EventSender) -> Option<Self> {
        let wake = EventHandle::new()?;
        let shared = Arc::new(Shared {
            quit: AtomicBool::new(false),
            cfg: Mutex::new(SharedConfig {
                model: cfg.model.clone(),
                preferred_mic: cfg.microphone.clone(),
                preferred_speaker: cfg.speaker.clone(),
                pause,
            }),
            wake,
            pending_uploads: AtomicUsize::new(0),
        });
        let worker_shared = Arc::clone(&shared);
        net::spawn("listen-capture", move || worker_main(worker_shared, tx));
        Some(Self { shared })
    }

    pub fn update_config(&self, cfg: &ListenCfg) {
        {
            let mut c = lock_cfg(&self.shared);
            c.model = cfg.model.clone();
            c.preferred_mic = cfg.microphone.clone();
            c.preferred_speaker = cfg.speaker.clone();
        }
        self.shared.wake.signal();
    }

    pub fn set_pause(&self, pause: PauseMode) {
        {
            let mut c = lock_cfg(&self.shared);
            c.pause = pause;
        }
        self.shared.wake.signal();
    }
}

impl Drop for CaptureWorker {
    fn drop(&mut self) {
        self.shared.quit.store(true, Ordering::Release);
        self.shared.wake.signal();
    }
}

/// Enumerates active capture (mic) and render (speaker) endpoints on a worker thread
/// and sends them to the UI thread.
pub fn fetch_devices_async(tx: EventSender) {
    net::spawn("listen-devices", move || {
        let (mics, speakers) = enumerate_all_devices();
        tx.send(AppEvent::Listen(ListenEvent::Devices { mics, speakers }));
    });
}

fn enumerate_all_devices() -> (Vec<AudioDevice>, Vec<AudioDevice>) {
    let Ok(enumerator) = (unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) }) else {
        return (Vec::new(), Vec::new());
    };
    (
        enumerate_flow(&enumerator, eCapture),
        enumerate_flow(&enumerator, eRender),
    )
}

fn enumerate_flow(enumerator: &IMMDeviceEnumerator, flow: EDataFlow) -> Vec<AudioDevice> {
    let default_id = unsafe { enumerator.GetDefaultAudioEndpoint(flow, eConsole) }
        .ok()
        .and_then(|d| device_id(&d));
    let Ok(collection) = (unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }) else {
        return Vec::new();
    };
    let count = unsafe { collection.GetCount() }.unwrap_or(0);
    let mut devices = Vec::new();
    for i in 0..count {
        let Ok(dev) = (unsafe { collection.Item(i) }) else { continue };
        let Some(id) = device_id(&dev) else { continue };
        let name = friendly_name(&dev).unwrap_or_else(|| {
            if flow == eCapture { "Microphone".into() } else { "Speakers".into() }
        });
        devices.push(AudioDevice {
            default: default_id.as_deref() == Some(id.as_str()),
            id,
            name,
        });
    }
    devices
}

fn device_id(d: &IMMDevice) -> Option<String> {
    unsafe {
        let p = d.GetId().ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

fn friendly_name(d: &IMMDevice) -> Option<String> {
    unsafe {
        let store = d.OpenPropertyStore(STGM_READ).ok()?;
        let v = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let s = v.to_string();
        (!s.is_empty()).then_some(s)
    }
}

fn resolve_endpoint(enumerator: &IMMDeviceEnumerator, flow: EDataFlow, preferred_id: &str) -> Option<(IMMDevice, String)> {
    if !preferred_id.is_empty() {
        let wide: Vec<u16> = preferred_id.encode_utf16().chain([0]).collect();
        if let Ok(dev) = unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) }
            && unsafe { dev.GetState() }.ok() == Some(DEVICE_STATE_ACTIVE)
            && let Some(id) = device_id(&dev)
        {
            return Some((dev, id));
        }
    }
    let dev = unsafe { enumerator.GetDefaultAudioEndpoint(flow, eConsole) }.ok()?;
    let id = device_id(&dev)?;
    Some((dev, id))
}

#[derive(Clone, Copy)]
enum SampleFmt {
    Float32,
    Pcm16,
    Pcm24,
    Pcm32,
}

#[derive(Clone, Copy)]
struct StreamFormat {
    sample_rate: u32,
    channels: usize,
    sample_fmt: SampleFmt,
}

struct WasapiStream {
    endpoint_id: String,
    client: IAudioClient,
    capture: IAudioCaptureClient,
    fmt: StreamFormat,
}

enum OpenError {
    NoDevice,
    AccessDenied,
    Failed,
}

impl WasapiStream {
    fn open(enumerator: &IMMDeviceEnumerator, flow: EDataFlow, preferred_id: &str, loopback: bool) -> Result<Self, OpenError> {
        let Some((device, endpoint_id)) = resolve_endpoint(enumerator, flow, preferred_id) else {
            return Err(OpenError::NoDevice);
        };
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(|_| OpenError::Failed)?;
        let mix_ptr = unsafe { client.GetMixFormat() }.map_err(|_| OpenError::Failed)?;
        let parsed = unsafe { parse_wave_format(mix_ptr) };
        let flags = if loopback { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
        let init_res = unsafe {
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, CAPTURE_BUFFER_HNS, 0, mix_ptr, None)
        };
        unsafe { CoTaskMemFree(Some(mix_ptr.cast())) };

        if let Err(e) = init_res {
            log::debug(&format!(
                "listen: wasapi init failed (loopback={loopback}): {:#010x}",
                e.code().0
            ));
            return Err(if e.code() == E_ACCESSDENIED {
                OpenError::AccessDenied
            } else {
                OpenError::Failed
            });
        }
        let Some(fmt) = parsed else {
            log::debug("listen: unsupported WASAPI mix format");
            return Err(OpenError::Failed);
        };
        let capture: IAudioCaptureClient = unsafe { client.GetService() }.map_err(|_| OpenError::Failed)?;
        if let Err(e) = unsafe { client.Start() } {
            log::debug(&format!("listen: wasapi start failed: {:#010x}", e.code().0));
            return Err(OpenError::Failed);
        }
        Ok(Self {
            endpoint_id,
            client,
            capture,
            fmt,
        })
    }

    /// Drains all available WASAPI packets as mono `f32` samples into `out`.
    fn drain(&self, out: &mut Vec<f32>) -> Result<(), ()> {
        loop {
            let packet = unsafe { self.capture.GetNextPacketSize() }.map_err(|_| ())?;
            if packet == 0 {
                break;
            }
            let mut data_ptr = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            unsafe { self.capture.GetBuffer(&mut data_ptr, &mut frames, &mut flags, None, None) }
                .map_err(|_| ())?;
            if frames > 0 {
                let silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data_ptr.is_null();
                if silent {
                    out.resize(out.len() + frames as usize, 0.0);
                } else {
                    unsafe { decode_frames_to_mono(data_ptr, frames as usize, self.fmt, out) };
                }
            }
            unsafe { self.capture.ReleaseBuffer(frames) }.map_err(|_| ())?;
        }
        Ok(())
    }
}

impl Drop for WasapiStream {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

unsafe fn parse_wave_format(ptr: *const WAVEFORMATEX) -> Option<StreamFormat> {
    if ptr.is_null() {
        return None;
    }
    let wfx = unsafe { std::ptr::read_unaligned(ptr) };
    let sample_rate = wfx.nSamplesPerSec;
    let channels = usize::from(wfx.nChannels);
    let bits = wfx.wBitsPerSample;
    if sample_rate == 0 || channels == 0 {
        return None;
    }
    let tag = wfx.wFormatTag;
    let cb_size = wfx.cbSize;
    let is_float = match tag {
        t if t == WAVE_FORMAT_IEEE_FLOAT => true,
        t if t == WAVE_FORMAT_PCM as u16 => false,
        t if t == WAVE_FORMAT_EXTENSIBLE && cb_size >= 22 => {
            // WAVEFORMATEXTENSIBLE layout: WAVEFORMATEX (18) + Samples (2) + dwChannelMask (4) + SubFormat (16).
            let sub_ptr = unsafe { (ptr as *const u8).add(size_of::<WAVEFORMATEX>() + 6) } as *const GUID;
            let sub = unsafe { std::ptr::read_unaligned(sub_ptr) };
            if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                true
            } else if sub == KSDATAFORMAT_SUBTYPE_PCM {
                false
            } else {
                return None;
            }
        }
        _ => return None,
    };
    let sample_fmt = match (is_float, bits) {
        (true, 32) => SampleFmt::Float32,
        (false, 16) => SampleFmt::Pcm16,
        (false, 24) => SampleFmt::Pcm24,
        (false, 32) => SampleFmt::Pcm32,
        _ => return None,
    };
    Some(StreamFormat {
        sample_rate,
        channels,
        sample_fmt,
    })
}

unsafe fn decode_frames_to_mono(ptr: *const u8, frames: usize, fmt: StreamFormat, out: &mut Vec<f32>) {
    let ch = fmt.channels;
    let inv = 1.0 / ch as f32;
    out.reserve(frames);
    match fmt.sample_fmt {
        SampleFmt::Float32 => {
            let bytes = unsafe { std::slice::from_raw_parts(ptr, frames * ch * 4) };
            for frame in bytes.chunks_exact(ch * 4) {
                let mut sum = 0.0f32;
                for s in frame.chunks_exact(4) {
                    sum += f32::from_le_bytes([s[0], s[1], s[2], s[3]]);
                }
                out.push(sum * inv);
            }
        }
        SampleFmt::Pcm16 => {
            let bytes = unsafe { std::slice::from_raw_parts(ptr, frames * ch * 2) };
            for frame in bytes.chunks_exact(ch * 2) {
                let mut sum = 0.0f32;
                for s in frame.chunks_exact(2) {
                    sum += f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0;
                }
                out.push(sum * inv);
            }
        }
        SampleFmt::Pcm24 => {
            let bytes = unsafe { std::slice::from_raw_parts(ptr, frames * ch * 3) };
            for frame in bytes.chunks_exact(ch * 3) {
                let mut sum = 0.0f32;
                for s in frame.chunks_exact(3) {
                    let v = ((i32::from(s[2]) << 24) | (i32::from(s[1]) << 16) | (i32::from(s[0]) << 8)) >> 8;
                    sum += v as f32 / 8_388_608.0;
                }
                out.push(sum * inv);
            }
        }
        SampleFmt::Pcm32 => {
            let bytes = unsafe { std::slice::from_raw_parts(ptr, frames * ch * 4) };
            for frame in bytes.chunks_exact(ch * 4) {
                let mut sum = 0.0f32;
                for s in frame.chunks_exact(4) {
                    sum += i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2_147_483_648.0;
                }
                out.push(sum * inv);
            }
        }
    }
}

fn cap_tail(buf: &mut Vec<f32>, max_samples: usize) {
    if buf.len() > max_samples {
        let drop_n = buf.len() - max_samples;
        buf.drain(..drop_n);
    }
}

/// Caps stale backlog, takes buffered mic/speaker chunks, and mixes them into
/// standardized 16 kHz stereo. When `pad_silence` is true and both buffers are
/// empty, pads 1 second of silence so the sliding window advances.
fn mix_step(
    step_mic: &mut Vec<f32>,
    mic_sr: u32,
    step_spk: &mut Vec<f32>,
    spk_sr: u32,
    pad_silence: bool,
) -> Vec<[f32; 2]> {
    cap_tail(step_mic, mic_sr as usize * MAX_STEP_SEC);
    cap_tail(step_spk, spk_sr as usize * MAX_STEP_SEC);

    let mut mic_chunk = std::mem::take(step_mic);
    let spk_chunk = std::mem::take(step_spk);
    if mic_chunk.is_empty() && spk_chunk.is_empty() {
        if pad_silence {
            mic_chunk.resize(TARGET_SAMPLE_RATE as usize, 0.0);
        } else {
            return Vec::new();
        }
    }

    mixer::mix_and_standardize(&mic_chunk, mic_sr, &spk_chunk, spk_sr, TARGET_SAMPLE_RATE)
}

/// Final drain when switching off or pausing: drains any sub-second WASAPI
/// samples, closes both streams immediately, mixes without padding silence,
/// uploads any completed windows and the partial buffer if it has new speech,
/// and leaves buffers/segmenter reset. Sends no `ListenStatus`.
#[allow(clippy::too_many_arguments)]
fn flush_and_stop(
    mic: &mut Option<WasapiStream>,
    spk: &mut Option<WasapiStream>,
    step_mic: &mut Vec<f32>,
    step_spk: &mut Vec<f32>,
    segmenter: &mut Segmenter,
    shared: &Arc<Shared>,
    api_key: &str,
    model: &str,
    tx: &EventSender,
) {
    let mic_sr = mic.as_ref().map_or(TARGET_SAMPLE_RATE, |m| m.fmt.sample_rate);
    let spk_sr = spk.as_ref().map_or(48_000, |s| s.fmt.sample_rate);
    if let Some(m) = mic.as_ref() {
        let _ = m.drain(step_mic);
    }
    if let Some(s) = spk.as_ref() {
        let _ = s.drain(step_spk);
    }
    // Drop streams before encoding/uploading so the microphone closes promptly.
    *mic = None;
    *spk = None;

    let mixed = mix_step(step_mic, mic_sr, step_spk, spk_sr, false);
    if !mixed.is_empty() {
        let outcome = segmenter.feed(&mixed);
        for window in outcome.segments {
            dispatch_upload(shared, api_key, model, window, tx, true);
        }
    }
    if let Some(tail) = segmenter.flush() {
        dispatch_upload(shared, api_key, model, tail, tx, true);
    }
}

fn worker_main(shared: Arc<Shared>, tx: EventSender) {
    let Ok(enumerator) = (unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) }) else {
        tx.send(AppEvent::Listen(ListenEvent::Status(ListenStatus::NoMicrophone)));
        return;
    };

    let mut mic: Option<WasapiStream> = None;
    let mut spk: Option<WasapiStream> = None;
    let mut segmenter = Segmenter::with_defaults();
    let mut step_mic: Vec<f32> = Vec::new();
    let mut step_spk: Vec<f32> = Vec::new();
    let mut last_tick = Instant::now();
    let mut last_step = Instant::now();
    let mut last_dev_check = Instant::now() - DEVICE_CHECK_INTERVAL;
    let mut last_mic_retry = Instant::now() - RETRY_INTERVAL;
    let mut last_spk_retry = Instant::now() - RETRY_INTERVAL;
    let mut last_status: Option<ListenStatus> = None;

    let mut send_status = |st: ListenStatus| {
        if last_status != Some(st) {
            last_status = Some(st);
            tx.send(AppEvent::Listen(ListenEvent::Status(st)));
        }
    };

    while !shared.quit.load(Ordering::Acquire) {
        let cfg_now = lock_cfg(&shared).clone();

        // Check Gemini API key: without it, capture nothing and park.
        let Some(api_key) = gemini::api_key() else {
            mic = None;
            spk = None;
            step_mic.clear();
            step_spk.clear();
            segmenter.reset();
            send_status(ListenStatus::NoKey);
            shared.wake.wait_ms(INFINITE);
            last_tick = Instant::now();
            last_step = Instant::now();
            continue;
        };

        // Check pause / scheduled auto-resume at 8:00 tomorrow.
        match cfg_now.pause {
            PauseMode::Indefinite => {
                flush_and_stop(
                    &mut mic,
                    &mut spk,
                    &mut step_mic,
                    &mut step_spk,
                    &mut segmenter,
                    &shared,
                    &api_key,
                    &cfg_now.model,
                    &tx,
                );
                send_status(ListenStatus::Paused);
                shared.wake.wait_ms(INFINITE);
                last_tick = Instant::now();
                last_step = Instant::now();
                continue;
            }
            PauseMode::Until(resume_at) => {
                let now_local = Local::now().naive_local();
                if now_local < resume_at {
                    flush_and_stop(
                        &mut mic,
                        &mut spk,
                        &mut step_mic,
                        &mut step_spk,
                        &mut segmenter,
                        &shared,
                        &api_key,
                        &cfg_now.model,
                        &tx,
                    );
                    send_status(ListenStatus::PausedUntil);
                    let remaining_ms = (resume_at - now_local)
                        .num_milliseconds()
                        .clamp(500, 60_000) as u32;
                    shared.wake.wait_ms(remaining_ms);
                    last_tick = Instant::now();
                    last_step = Instant::now();
                    continue;
                } else {
                    lock_cfg(&shared).pause = PauseMode::Active;
                    tx.send(AppEvent::Listen(ListenEvent::AutoResumed));
                }
            }
            PauseMode::Active => {}
        }

        // Standby / thread-stall guard: discard backlog and reopen streams.
        let now = Instant::now();
        if now.saturating_duration_since(last_tick).as_secs_f64() > CAPTURE_STALL_SEC {
            log::debug("listen: capture stalled (likely standby); reopening streams");
            mic = None;
            spk = None;
            step_mic.clear();
            step_spk.clear();
            segmenter.reset();
            last_step = now;
        }
        last_tick = now;

        // Periodically detect device changes (headset plugged in / default changed / preferred returned).
        if now.saturating_duration_since(last_dev_check) >= DEVICE_CHECK_INTERVAL {
            last_dev_check = now;
            if let Some(m) = &mic {
                let want = resolve_endpoint(&enumerator, eCapture, &cfg_now.preferred_mic).map(|(_, id)| id);
                if want.as_deref() != Some(m.endpoint_id.as_str()) {
                    mic = None;
                }
            }
            if let Some(s) = &spk {
                let want = resolve_endpoint(&enumerator, eRender, &cfg_now.preferred_speaker).map(|(_, id)| id);
                if want.as_deref() != Some(s.endpoint_id.as_str()) {
                    spk = None;
                }
            }
        }

        // Ensure microphone stream is open.
        if mic.is_none() && now.saturating_duration_since(last_mic_retry) >= RETRY_INTERVAL {
            last_mic_retry = now;
            match WasapiStream::open(&enumerator, eCapture, &cfg_now.preferred_mic, false) {
                Ok(stream) => {
                    mic = Some(stream);
                    send_status(ListenStatus::Listening);
                }
                Err(OpenError::NoDevice) => {
                    send_status(ListenStatus::NoMicrophone);
                }
                Err(OpenError::AccessDenied) => {
                    send_status(ListenStatus::MicBlocked);
                }
                Err(OpenError::Failed) => {
                    send_status(ListenStatus::NoMicrophone);
                }
            }
        }

        // Ensure speaker loopback stream is open (optional: mic-only PCs still work).
        if spk.is_none() && now.saturating_duration_since(last_spk_retry) >= RETRY_INTERVAL {
            last_spk_retry = now;
            if let Ok(stream) = WasapiStream::open(&enumerator, eRender, &cfg_now.preferred_speaker, true) {
                spk = Some(stream);
            }
        }

        // If no microphone is available, wait quietly until retry or wake.
        if mic.is_none() {
            shared.wake.wait_ms(500);
            continue;
        }

        // Drain both WASAPI capture buffers (non-blocking).
        if let Some(m) = &mic
            && m.drain(&mut step_mic).is_err()
        {
            log::debug("listen: mic stream lost; will reopen");
            mic = None;
        }
        if let Some(s) = &spk
            && s.drain(&mut step_spk).is_err()
        {
            log::debug("listen: speaker loopback stream lost; will reopen");
            spk = None;
        }

        // Every ~1 second, standardize, run VAD, and emit ready speech windows.
        if now.saturating_duration_since(last_step) >= Duration::from_secs(1) {
            last_step = now;
            let mic_sr = mic.as_ref().map_or(TARGET_SAMPLE_RATE, |m| m.fmt.sample_rate);
            let spk_sr = spk.as_ref().map_or(48_000, |s| s.fmt.sample_rate);

            let mixed = mix_step(&mut step_mic, mic_sr, &mut step_spk, spk_sr, true);
            let outcome = segmenter.feed(&mixed);
            send_status(if outcome.speech_active {
                ListenStatus::SpeechHeard
            } else {
                ListenStatus::Listening
            });

            for window in outcome.segments {
                dispatch_upload(&shared, &api_key, &cfg_now.model, window, &tx, false);
            }
        }

        shared.wake.wait_ms(POLL_INTERVAL_MS);
    }

    // Flush any speech still waiting in the buffer when switched off.
    if let Some(api_key) = gemini::api_key() {
        let model = lock_cfg(&shared).model.clone();
        flush_and_stop(
            &mut mic,
            &mut spk,
            &mut step_mic,
            &mut step_spk,
            &mut segmenter,
            &shared,
            &api_key,
            &model,
            &tx,
        );
    }
    // `mic` and `spk` stop and close cleanly on drop.
}

fn dispatch_upload(
    shared: &Arc<Shared>,
    api_key: &str,
    model: &str,
    stereo_pcm: Vec<[f32; 2]>,
    tx: &EventSender,
    force: bool,
) {
    let prev = shared.pending_uploads.fetch_add(1, Ordering::AcqRel);
    if !force && prev >= MAX_PENDING_UPLOADS {
        shared.pending_uploads.fetch_sub(1, Ordering::AcqRel);
        log::debug("listen: too many transcriptions in flight; skipping segment");
        return;
    }

    let wav_bytes = mixer::encode_wav_stereo(&stereo_pcm, TARGET_SAMPLE_RATE);
    if wav_bytes.is_empty() {
        shared.pending_uploads.fetch_sub(1, Ordering::AcqRel);
        return;
    }

    let key = api_key.to_string();
    let model = if model.trim().is_empty() {
        crate::config::LISTEN_DEFAULT_MODEL.to_string()
    } else {
        model.to_string()
    };
    let shared_ref = Arc::clone(shared);
    let tx = tx.clone();

    net::spawn("listen-upload", move || {
        let res = gemini::transcribe_wav(&key, &model, &wav_bytes, &stereo_pcm, TARGET_SAMPLE_RATE);
        shared_ref.pending_uploads.fetch_sub(1, Ordering::AcqRel);
        match res {
            Ok(text) if !text.trim().is_empty() => {
                let dir = transcript::transcripts_dir();
                match transcript::append_entry_to(&dir, &text, transcript::FOLDER_SIZE_CAP_BYTES) {
                    Ok(_) => {
                        let lines = transcript::read_today_lines(&dir);
                        tx.send(AppEvent::Listen(ListenEvent::TranscriptUpdated(lines)));
                    }
                    Err(e) => {
                        log::debug(&format!("listen: failed writing transcript: {e}"));
                        tx.send(AppEvent::Listen(ListenEvent::Error(
                            k!("Could not save the transcript file."),
                        )));
                    }
                }
            }
            Ok(_) => {}
            Err(msg) => {
                tx.send(AppEvent::Listen(ListenEvent::Error(msg)));
            }
        }
    });
}

/// Computes the local resume time for "Pause until 8:00 tomorrow".
pub fn pause_until_8am_now() -> PauseMode {
    PauseMode::Until(next_8am_tomorrow(Local::now().naive_local()))
}
