//! Dedicated audio render and `waveOut` output thread for Lofi playback.
//!
//! No thread or audio device exists until `LofiPlayer::start` is called (on the
//! first Play click). Pausing fades out smoothly, closes the `waveOut` device,
//! and parks the thread on a Win32 event at zero CPU. If the device disappears
//! (e.g. headphones unplugged), playback pauses cleanly and notifies the UI.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    CALLBACK_EVENT, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE,
    waveOutClose, waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader,
    waveOutWrite,
};
use windows::Win32::Media::MMSYSERR_NOERROR;
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::PSTR;

use super::sound::engine::Engine;
use super::sound::theory::Mood;
use super::{LofiEvent, TuneInfo, mood_to_engine, volume_to_gain};
use crate::config::{LofiCfg, LofiMood};
use crate::events::{AppEvent, EventSender};
use crate::log;

pub const SAMPLE_RATE: u32 = 32_000;
const CHANNELS: u16 = 2;
const NUM_BUFFERS: usize = 4;
/// 2048 stereo frames = 64 ms at 32 kHz.
const BUFFER_FRAMES: usize = 2048;
const BUFFER_SAMPLES: usize = BUFFER_FRAMES * (CHANNELS as usize);
/// Max wait for a buffer to return from a healthy device before treating it as lost.
const DEVICE_WAIT_MS: u32 = 2000;
/// Bounded total time to render fade-out and drain queued buffers on pause/stop.
const FADE_DRAIN_BUDGET: Duration = Duration::from_millis(480);

// `WAVEHDR` is `#[repr(C, packed(1))]` in the `windows` crate; we wrap it in an
// 8-byte aligned struct and verify `dwFlags` sits at a 4-byte aligned offset so
// volatile accesses to `dwFlags` are sound.
const _: () = assert!(std::mem::offset_of!(WAVEHDR, dwFlags).is_multiple_of(4));

/// Wrapper around a Win32 event `HANDLE` that is safe to share across threads.
struct EventHandle(HANDLE);

unsafe impl Send for EventHandle {}
unsafe impl Sync for EventHandle {}

impl EventHandle {
    fn new(manual_reset: bool) -> Option<Self> {
        let h = unsafe { CreateEventW(None, manual_reset, false, None) }.ok()?;
        if h.is_invalid() { None } else { Some(Self(h)) }
    }

    fn signal(&self) {
        unsafe {
            let _ = SetEvent(self.0);
        }
    }

    fn reset(&self) {
        unsafe {
            let _ = ResetEvent(self.0);
        }
    }

    fn raw(&self) -> HANDLE {
        self.0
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

struct SharedState {
    playing: AtomicBool,
    quit: AtomicBool,
    mood: AtomicU32,
    volume_pct: AtomicU32,
    crackle: AtomicBool,
    rain: AtomicBool,
    next_tune_gen: AtomicU32,
    cmd_event: EventHandle,
}

/// Owns the `"lofi-audio"` thread. Dropping it stops playback and joins the thread.
pub struct LofiPlayer {
    shared: Arc<SharedState>,
    thread: Option<JoinHandle<()>>,
}

impl LofiPlayer {
    pub fn start(cfg: &LofiCfg, seed: u64, tx: EventSender) -> Option<Self> {
        let cmd_event = EventHandle::new(false)?;
        let initial_mood = mood_to_engine(cfg.mood);
        let initial = cfg.clone();
        let shared = Arc::new(SharedState {
            playing: AtomicBool::new(true),
            quit: AtomicBool::new(false),
            mood: AtomicU32::new(initial_mood.to_u32()),
            volume_pct: AtomicU32::new(cfg.volume.min(100)),
            crackle: AtomicBool::new(cfg.crackle),
            rain: AtomicBool::new(cfg.rain),
            next_tune_gen: AtomicU32::new(0),
            cmd_event,
        });

        let thread_shared = Arc::clone(&shared);
        let thread = match thread::Builder::new()
            .name("lofi-audio".into())
            .spawn(move || audio_thread_main(thread_shared, initial, seed, tx))
        {
            Ok(h) => h,
            Err(e) => {
                log::debug(&format!("lofi-audio thread failed: {e}"));
                return None;
            }
        };

        Some(Self { shared, thread: Some(thread) })
    }

    pub fn play(&self) {
        self.shared.playing.store(true, Ordering::Release);
        self.shared.cmd_event.signal();
    }

    pub fn pause(&self) {
        self.shared.playing.store(false, Ordering::Release);
        self.shared.cmd_event.signal();
    }

    pub fn next_tune(&self) {
        self.shared.next_tune_gen.fetch_add(1, Ordering::AcqRel);
        self.shared.cmd_event.signal();
    }

    pub fn set_mood(&self, mood: LofiMood) {
        self.shared.mood.store(mood_to_engine(mood).to_u32(), Ordering::Release);
        self.shared.cmd_event.signal();
    }

    pub fn set_volume(&self, volume_pct: u32) {
        self.shared.volume_pct.store(volume_pct.min(100), Ordering::Release);
        self.shared.cmd_event.signal();
    }

    pub fn set_crackle(&self, enabled: bool) {
        self.shared.crackle.store(enabled, Ordering::Release);
        self.shared.cmd_event.signal();
    }

    pub fn set_rain(&self, enabled: bool) {
        self.shared.rain.store(enabled, Ordering::Release);
        self.shared.cmd_event.signal();
    }

    pub fn stop(&mut self) {
        self.shared.quit.store(true, Ordering::Release);
        self.shared.cmd_event.signal();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for LofiPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[repr(C, align(8))]
struct AlignedWaveHdr(WAVEHDR);

struct WaveOutDevice {
    handle: HWAVEOUT,
    wave_event: EventHandle,
    buffers: Box<[[i16; BUFFER_SAMPLES]; NUM_BUFFERS]>,
    headers: Box<[AlignedWaveHdr; NUM_BUFFERS]>,
    prepared: [bool; NUM_BUFFERS],
}

impl WaveOutDevice {
    fn open() -> Option<Self> {
        let wave_event = EventHandle::new(false)?;
        let wfx = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: CHANNELS,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * (CHANNELS as u32) * 2,
            nBlockAlign: CHANNELS * 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };

        let mut handle = HWAVEOUT::default();
        let res = unsafe {
            waveOutOpen(
                Some(&mut handle),
                WAVE_MAPPER,
                &wfx,
                Some(wave_event.raw().0 as usize),
                None,
                CALLBACK_EVENT,
            )
        };
        if res != MMSYSERR_NOERROR || handle.is_invalid() {
            log::debug(&format!("lofi: waveOutOpen failed ({res})"));
            return None;
        }

        let mut buffers = Box::new([[0i16; BUFFER_SAMPLES]; NUM_BUFFERS]);
        let mut headers: Box<[AlignedWaveHdr; NUM_BUFFERS]> =
            Box::new(std::array::from_fn(|_| AlignedWaveHdr(WAVEHDR::default())));
        let mut prepared = [false; NUM_BUFFERS];

        for i in 0..NUM_BUFFERS {
            headers[i].0.lpData = PSTR(buffers[i].as_mut_ptr().cast::<u8>());
            headers[i].0.dwBufferLength = (BUFFER_SAMPLES * 2) as u32;
            let prep = unsafe {
                waveOutPrepareHeader(handle, &mut headers[i].0, size_of::<WAVEHDR>() as u32)
            };
            if prep != MMSYSERR_NOERROR {
                unsafe {
                    waveOutReset(handle);
                    for header in headers.iter_mut().take(i) {
                        waveOutUnprepareHeader(handle, &mut header.0, size_of::<WAVEHDR>() as u32);
                    }
                    waveOutClose(handle);
                }
                return None;
            }
            prepared[i] = true;
            // Mark initially as done so the fill loop submits all buffers.
            headers[i].0.dwFlags |= WHDR_DONE;
        }

        Some(Self { handle, wave_event, buffers, headers, prepared })
    }

    fn write_buffer(&mut self, idx: usize) -> bool {
        unsafe {
            let flags_ptr = std::ptr::addr_of_mut!(self.headers[idx].0.dwFlags);
            let flags = std::ptr::read_volatile(flags_ptr);
            std::ptr::write_volatile(flags_ptr, flags & !WHDR_DONE);
        }
        let res = unsafe {
            waveOutWrite(self.handle, &mut self.headers[idx].0, size_of::<WAVEHDR>() as u32)
        };
        res == MMSYSERR_NOERROR
    }

    #[inline]
    fn is_done(&self, idx: usize) -> bool {
        // Volatile read because the WinMM driver thread writes WHDR_DONE asynchronously.
        let flags = unsafe {
            let flags_ptr = std::ptr::addr_of!(self.headers[idx].0.dwFlags);
            std::ptr::read_volatile(flags_ptr)
        };
        (flags & WHDR_DONE) != 0
    }

    fn any_done(&self) -> Option<usize> {
        (0..NUM_BUFFERS).find(|&i| self.is_done(i))
    }

    fn all_done(&self) -> bool {
        (0..NUM_BUFFERS).all(|i| self.is_done(i))
    }
}

impl Drop for WaveOutDevice {
    fn drop(&mut self) {
        unsafe {
            waveOutReset(self.handle);
            for i in 0..NUM_BUFFERS {
                if self.prepared[i] {
                    waveOutUnprepareHeader(
                        self.handle,
                        &mut self.headers[i].0,
                        size_of::<WAVEHDR>() as u32,
                    );
                }
            }
            waveOutClose(self.handle);
        }
    }
}

enum FadeOutcome {
    Done,
    Resumed,
}

/// Renders a brief fade-out buffer and drains queued buffers within `FADE_DRAIN_BUDGET`.
#[allow(clippy::too_many_arguments)]
fn fade_out_and_drain(
    dev: &mut WaveOutDevice,
    shared: &SharedState,
    engine: &mut Engine,
    float_buf: &mut [f32; BUFFER_SAMPLES],
    play_fade: &mut f32,
    cur_vol: &mut f32,
    target_vol: f32,
    vol_ramp_step: f32,
    fade_step: f32,
) -> FadeOutcome {
    let start = Instant::now();
    let handles = [dev.wave_event.raw(), shared.cmd_event.raw()];

    let mut free_idx = dev.any_done();
    while free_idx.is_none() {
        let quitting = shared.quit.load(Ordering::Acquire);
        if !quitting && shared.playing.load(Ordering::Acquire) {
            return FadeOutcome::Resumed;
        }
        let Some(rem) = FADE_DRAIN_BUDGET.checked_sub(start.elapsed()) else {
            return FadeOutcome::Done;
        };
        let wait_ms = rem.as_millis().clamp(1, u32::MAX as u128) as u32;
        dev.wave_event.reset();
        free_idx = dev.any_done();
        if free_idx.is_some() {
            break;
        }
        unsafe {
            WaitForMultipleObjects(&handles, false, wait_ms);
        }
        free_idx = dev.any_done();
    }

    if let Some(idx) = free_idx {
        engine.render(float_buf);
        let pcm = &mut dev.buffers[idx];
        for f in 0..BUFFER_FRAMES {
            *play_fade = (*play_fade - fade_step).max(0.0);
            *cur_vol = ramp_toward(*cur_vol, target_vol, vol_ramp_step);
            let g = *cur_vol * *play_fade;
            pcm[f * 2] = float_to_i16(float_buf[f * 2] * g);
            pcm[f * 2 + 1] = float_to_i16(float_buf[f * 2 + 1] * g);
        }
        if !dev.write_buffer(idx) {
            return FadeOutcome::Done;
        }
    }

    while !dev.all_done() {
        let quitting = shared.quit.load(Ordering::Acquire);
        if !quitting && shared.playing.load(Ordering::Acquire) {
            return FadeOutcome::Resumed;
        }
        let Some(rem) = FADE_DRAIN_BUDGET.checked_sub(start.elapsed()) else {
            return FadeOutcome::Done;
        };
        let wait_ms = rem.as_millis().clamp(1, u32::MAX as u128) as u32;
        dev.wave_event.reset();
        if dev.all_done() {
            break;
        }
        unsafe {
            WaitForMultipleObjects(&handles, false, wait_ms);
        }
    }

    FadeOutcome::Done
}

fn send_tune(tx: &EventSender, engine: &Engine) {
    let info = TuneInfo::from_tune(engine.current_tune(), engine.tune_index());
    tx.send(AppEvent::Lofi(LofiEvent::Tune(info)));
}

fn audio_thread_main(shared: Arc<SharedState>, initial: LofiCfg, seed: u64, tx: EventSender) {
    let mut engine = Engine::with_mood(seed, SAMPLE_RATE, mood_to_engine(initial.mood));
    engine.set_crackle(initial.crackle);
    engine.set_rain(initial.rain);

    let mut last_mood = engine.mood();
    let mut last_crackle = initial.crackle;
    let mut last_rain = initial.rain;
    let mut last_next_gen = 0u32;
    let mut last_tune_index = engine.tune_index();
    send_tune(&tx, &engine);

    let mut cur_vol = volume_to_gain(initial.volume);
    let vol_ramp_step = 1.0 / (0.04 * SAMPLE_RATE as f32);
    // 48 ms fade-out / 32 ms fade-in so one 64 ms buffer always reaches 0.0 cleanly.
    let fade_out_step = 1.0 / (0.048 * SAMPLE_RATE as f32);
    let fade_in_step = 1.0 / (0.032 * SAMPLE_RATE as f32);

    let mut float_buf = [0.0f32; BUFFER_SAMPLES];

    loop {
        if shared.quit.load(Ordering::Acquire) {
            break;
        }

        // While paused, keep the audio device closed and sleep on cmd_event (zero CPU).
        if !shared.playing.load(Ordering::Acquire) {
            unsafe {
                WaitForSingleObject(shared.cmd_event.raw(), INFINITE);
            }
            continue;
        }

        let Some(mut dev) = WaveOutDevice::open() else {
            shared.playing.store(false, Ordering::Release);
            tx.send(AppEvent::Lofi(LofiEvent::DeviceLost));
            continue;
        };

        let mut play_fade = 0.0f32;
        let mut device_failed = false;

        'playing: loop {
            let mood = Mood::from_u32(shared.mood.load(Ordering::Acquire));
            if mood != last_mood {
                last_mood = mood;
                engine.set_mood(mood);
            }
            let crackle = shared.crackle.load(Ordering::Acquire);
            if crackle != last_crackle {
                last_crackle = crackle;
                engine.set_crackle(crackle);
            }
            let rain = shared.rain.load(Ordering::Acquire);
            if rain != last_rain {
                last_rain = rain;
                engine.set_rain(rain);
            }
            let next_gen = shared.next_tune_gen.load(Ordering::Acquire);
            if next_gen != last_next_gen {
                last_next_gen = next_gen;
                engine.next_tune();
            }

            let target_vol = volume_to_gain(shared.volume_pct.load(Ordering::Acquire));

            if shared.quit.load(Ordering::Acquire) || !shared.playing.load(Ordering::Acquire) {
                match fade_out_and_drain(
                    &mut dev,
                    &shared,
                    &mut engine,
                    &mut float_buf,
                    &mut play_fade,
                    &mut cur_vol,
                    target_vol,
                    vol_ramp_step,
                    fade_out_step,
                ) {
                    FadeOutcome::Done => break 'playing,
                    FadeOutcome::Resumed => continue 'playing,
                }
            }

            for i in 0..NUM_BUFFERS {
                if dev.is_done(i) {
                    engine.render(&mut float_buf);
                    if engine.tune_index() != last_tune_index {
                        last_tune_index = engine.tune_index();
                        send_tune(&tx, &engine);
                    }
                    let pcm = &mut dev.buffers[i];
                    for f in 0..BUFFER_FRAMES {
                        if play_fade < 1.0 {
                            play_fade = (play_fade + fade_in_step).min(1.0);
                        }
                        cur_vol = ramp_toward(cur_vol, target_vol, vol_ramp_step);
                        let g = cur_vol * play_fade;
                        pcm[f * 2] = float_to_i16(float_buf[f * 2] * g);
                        pcm[f * 2 + 1] = float_to_i16(float_buf[f * 2 + 1] * g);
                    }
                    if !dev.write_buffer(i) {
                        device_failed = true;
                        break 'playing;
                    }
                }
            }

            if dev.any_done().is_none() {
                dev.wave_event.reset();
                if dev.any_done().is_none() {
                    let handles = [dev.wave_event.raw(), shared.cmd_event.raw()];
                    let wait = unsafe { WaitForMultipleObjects(&handles, false, DEVICE_WAIT_MS) };
                    if wait == WAIT_TIMEOUT {
                        if dev.any_done().is_none() {
                            device_failed = true;
                            break 'playing;
                        }
                    } else if wait != WAIT_OBJECT_0 && wait != windows::Win32::Foundation::WAIT_EVENT(WAIT_OBJECT_0.0 + 1) {
                        device_failed = true;
                        break 'playing;
                    }
                }
            }
        }

        // Closes the audio device before sleeping or notifying the UI.
        drop(dev);

        if device_failed && !shared.quit.load(Ordering::Acquire) {
            log::debug("lofi: audio device lost, pausing");
            shared.playing.store(false, Ordering::Release);
            tx.send(AppEvent::Lofi(LofiEvent::DeviceLost));
        }
    }
}

#[inline]
fn ramp_toward(cur: f32, target: f32, step: f32) -> f32 {
    if cur < target {
        (cur + step).min(target)
    } else if cur > target {
        (cur - step).max(target)
    } else {
        cur
    }
}

#[inline]
fn float_to_i16(x: f32) -> i16 {
    (x.clamp(-1.0, 1.0) * 32767.0).round() as i16
}
