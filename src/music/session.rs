//! Media sessions from Windows' media controls (GSMTC): every app that shows
//! up in the Windows volume flyout — browser tabs, Spotify, Lofi, media players.
//!
//! All WinRT work happens on threadpool/MTA threads; the UI thread only gets
//! `AppEvent::Media` snapshots for now-playing on the closed island.

use std::sync::{Arc, Mutex, Weak};

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::core::Result;

use super::MediaSnapshot;
use super::timeline::{ART_RETRIES, SessionState, art_retry_due, choose_art, pick_session};
use crate::events::{AppEvent, EventSender};
use crate::log;

/// Largest thumbnail we read (bytes); art is small, this guards odd sources.
const MAX_ART_BYTES: u32 = 4 * 1024 * 1024;
/// Wait between looks for art that arrives after the title.
const ART_RETRY_MS: u64 = 700;

struct Tracked {
    session: Session,
    id: String,
    playing: bool,
    last_active_ms: u64,
    tokens: [i64; 2],
}

#[derive(Default)]
struct State {
    manager: Option<Manager>,
    sessions: Vec<Tracked>,
    art_key: Option<(String, String)>,
    art: Option<Arc<Vec<u8>>>,
    art_before: Option<Arc<Vec<u8>>>,
    art_tries: u8,
    art_pending: bool,
    last_sent: Option<Option<MediaSnapshot>>,
}

struct Shared {
    tx: EventSender,
    state: Mutex<State>,
}

pub struct MusicService {
    shared: Arc<Shared>,
}

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

impl MusicService {
    pub fn start(tx: EventSender) -> Self {
        let shared = Arc::new(Shared { tx, state: Mutex::new(State::default()) });
        let weak = Arc::downgrade(&shared);
        let spawned = std::thread::Builder::new().name("music".into()).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            if let Err(e) = init(&weak) {
                log::debug(&format!("media sessions unavailable: {e}"));
            }
        });
        if let Err(e) = spawned {
            log::debug(&format!("music thread failed: {e}"));
        }
        MusicService { shared }
    }
}

impl Drop for MusicService {
    fn drop(&mut self) {
        if let Ok(mut st) = self.shared.state.lock() {
            for t in st.sessions.drain(..) {
                unsubscribe(&t);
            }
            if let Some(m) = st.manager.take() {
                drop(m);
            }
        }
    }
}

fn init(weak: &Weak<Shared>) -> Result<()> {
    let manager = Manager::RequestAsync()?.join()?;
    let w = weak.clone();
    manager.SessionsChanged(&TypedEventHandler::new(move |_, _| {
        refresh(&w);
        Ok(())
    }))?;
    let w = weak.clone();
    manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        refresh(&w);
        Ok(())
    }))?;
    if let Some(shared) = weak.upgrade() {
        if let Ok(mut st) = shared.state.lock() {
            st.manager = Some(manager);
        }
    }
    refresh(weak);
    Ok(())
}

fn subscribe(session: &Session, weak: &Weak<Shared>) -> [i64; 2] {
    let mk = || {
        let w = weak.clone();
        move || refresh(&w)
    };
    let a = mk();
    let b = mk();
    [
        session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
            a();
            Ok(())
        })),
        session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            b();
            Ok(())
        })),
    ]
    .map(|r| r.unwrap_or(0))
}

fn unsubscribe(t: &Tracked) {
    let [a, b] = t.tokens;
    let _ = t.session.RemoveMediaPropertiesChanged(a);
    let _ = t.session.RemovePlaybackInfoChanged(b);
}

fn is_playing(s: &Session) -> bool {
    s.GetPlaybackInfo().and_then(|p| p.PlaybackStatus()).map(|st| st == Status::Playing).unwrap_or(false)
}

fn refresh(weak: &Weak<Shared>) {
    let Some(shared) = weak.upgrade() else { return };
    let Ok(mut st) = shared.state.lock() else { return };
    let Some(manager) = st.manager.clone() else { return };
    let now = now_ms();

    let list: Vec<Session> = manager.GetSessions().map(|v| v.into_iter().collect()).unwrap_or_default();
    let mut kept = Vec::with_capacity(list.len());
    let mut old = std::mem::take(&mut st.sessions);
    for s in list {
        let t = match old.iter().position(|t| t.session == s) {
            Some(i) => old.swap_remove(i),
            None => Tracked {
                id: s.SourceAppUserModelId().map(|h| h.to_string_lossy()).unwrap_or_default(),
                tokens: subscribe(&s, weak),
                session: s,
                playing: false,
                last_active_ms: now,
            },
        };
        kept.push(t);
    }
    for gone in &old {
        unsubscribe(gone);
    }
    for t in &mut kept {
        let playing = is_playing(&t.session);
        if playing && !t.playing {
            t.last_active_ms = now;
        }
        t.playing = playing;
    }
    st.sessions = kept;

    let current = manager.GetCurrentSession().ok().and_then(|s| st.sessions.iter().position(|t| t.session == s));
    let current_id = current.map(|i| st.sessions[i].id.clone());
    let states: Vec<SessionState> = st
        .sessions
        .iter()
        .map(|t| SessionState { id: t.id.clone(), playing: t.playing, last_active_ms: t.last_active_ms })
        .collect();
    let pick = pick_session(&states, current_id.as_deref())
        .map(|i| if !states[i].playing && current.is_some() { current.unwrap_or(i) } else { i });

    let snap = pick.and_then(|i| snapshot(&mut st, i));
    let retry = snap.is_some() && wants_art_retry(&mut st);
    let changed = st.last_sent.as_ref() != Some(&snap);
    if changed {
        st.last_sent = Some(snap.clone());
    }
    drop(st);
    if changed {
        shared.tx.send(AppEvent::Media(snap));
    }
    if retry {
        let w = weak.clone();
        let spawned = std::thread::Builder::new().name("music-art".into()).spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(ART_RETRY_MS));
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            if let Some(shared) = w.upgrade()
                && let Ok(mut st) = shared.state.lock()
            {
                st.art_pending = false;
            }
            refresh(&w);
        });
        if let Err(e) = spawned {
            log::debug(&format!("art retry thread failed: {e}"));
            if let Ok(mut st) = shared.state.lock() {
                st.art_pending = false;
            }
        }
    }
}

fn wants_art_retry(st: &mut State) -> bool {
    let due = !st.art_pending && art_retry_due(st.art_tries);
    if due {
        st.art_tries += 1;
        st.art_pending = true;
    }
    due
}

const APPLE_MUSIC_ID: &str = "applemusic";
const APPLE_SEPARATORS: [&str; 2] = [" \u{2014} ", " \u{2013} "];

fn clean_artist(app_id: &str, artist: &str, album: &str) -> String {
    if !album.is_empty() || !app_id.to_ascii_lowercase().contains(APPLE_MUSIC_ID) {
        return artist.to_string();
    }
    APPLE_SEPARATORS
        .iter()
        .find_map(|sep| artist.split_once(sep))
        .map(|(a, _)| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| artist.to_string())
}

fn snapshot(st: &mut State, i: usize) -> Option<MediaSnapshot> {
    let t = &st.sessions[i];
    let props = t.session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let title = props.Title().map(|h| h.to_string_lossy()).unwrap_or_default();
    let raw_artist = props.Artist().map(|h| h.to_string_lossy()).unwrap_or_default();
    let album = props.AlbumTitle().map(|h| h.to_string_lossy()).unwrap_or_default();
    let artist = clean_artist(&t.id, &raw_artist, &album);
    let playing = t.playing;

    let key = (title.clone(), artist.clone());
    if st.art_key.as_ref() != Some(&key) {
        st.art_before = st.art.take().or(st.art_before.take());
        st.art_key = Some(key);
        st.art_tries = 0;
    }
    if st.art_tries <= ART_RETRIES {
        let settled = st.art_tries == ART_RETRIES && !st.art_pending;
        let read = read_thumbnail(&props).map(Arc::new);
        st.art = choose_art(read, st.art.take(), st.art_before.as_ref(), settled);
        if settled {
            st.art_tries += 1;
        }
    }
    Some(MediaSnapshot { title, artist, playing, art: st.art.clone() })
}

fn read_thumbnail(props: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties) -> Option<Vec<u8>> {
    let stream = props.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > MAX_ART_BYTES as u64 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
    let n = reader.LoadAsync(size as u32).ok()?.join().ok()?;
    let mut buf = vec![0u8; n as usize];
    reader.ReadBytes(&mut buf).ok()?;
    Some(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPLE: &str = "AppleInc.AppleMusicWin_nzyj5cx40ttqa!App";

    #[test]
    fn apple_music_artist_is_split_from_album() {
        assert_eq!(clean_artist(APPLE, "Queen \u{2014} A Night at the Opera", ""), "Queen");
        assert_eq!(clean_artist(APPLE, "Queen \u{2013} Jazz", ""), "Queen");
        assert_eq!(clean_artist(APPLE, "AC-DC", ""), "AC-DC");
        assert_eq!(clean_artist("Spotify.exe", "Queen \u{2014} Jazz", ""), "Queen \u{2014} Jazz");
    }
}
