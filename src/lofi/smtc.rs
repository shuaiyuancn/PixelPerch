//! Windows' media controls (SMTC) for Lofi playback.
//!
//! Created lazily when Lofi starts playing so PixelPerch never appears in the
//! media flyout before the user presses Play. Dropping it clears metadata and
//! disables SMTC so PixelPerch leaves the media controls when stopped.

use windows::Foundation::TypedEventHandler;
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls,
    SystemMediaTransportControlsButton as Button,
    SystemMediaTransportControlsButtonPressedEventArgs as ButtonArgs,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::core::{HSTRING, Result, factory};

use super::{LofiEvent, MediaCmd, TuneInfo, media_artist, media_title};
use crate::config::LofiMood;
use crate::events::{AppEvent, EventSender};
use crate::log;

pub struct LofiSmtc {
    smtc: SystemMediaTransportControls,
    token: i64,
}

impl LofiSmtc {
    /// Attaches SMTC to PixelPerch's window and forwards button presses to the UI thread.
    pub fn new(hwnd: HWND, tx: EventSender) -> Option<Self> {
        match init(hwnd, tx) {
            Ok(s) => Some(s),
            Err(e) => {
                log::debug(&format!("lofi: SMTC unavailable: {e}"));
                None
            }
        }
    }

    /// Updates playback state and metadata shown in Windows' media controls.
    pub fn set_state(&self, playing: bool, mood: LofiMood, tune: Option<&TuneInfo>) {
        if let Err(e) = update(&self.smtc, playing, mood, tune) {
            log::debug(&format!("lofi: SMTC update failed: {e}"));
        }
    }

    /// Leaves Windows' media controls.
    pub fn clear(&self) {
        let _ = self.smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed);
        if let Ok(updater) = self.smtc.DisplayUpdater() {
            let _ = updater.ClearAll();
            let _ = updater.Update();
        }
        let _ = self.smtc.SetIsEnabled(false);
    }
}

impl Drop for LofiSmtc {
    fn drop(&mut self) {
        self.clear();
        let _ = self.smtc.RemoveButtonPressed(self.token);
    }
}

fn init(hwnd: HWND, tx: EventSender) -> Result<LofiSmtc> {
    let interop: ISystemMediaTransportControlsInterop =
        factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
    let smtc: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd)? };

    smtc.SetIsPlayEnabled(true)?;
    smtc.SetIsPauseEnabled(true)?;
    smtc.SetIsNextEnabled(true)?;
    smtc.SetIsStopEnabled(true)?;
    smtc.SetIsPreviousEnabled(false)?;

    let token = smtc.ButtonPressed(&TypedEventHandler::new(
        move |_, args: windows::core::Ref<ButtonArgs>| {
            if let Some(a) = args.as_ref()
                && let Ok(btn) = a.Button()
                && let Some(cmd) = map_button(btn)
            {
                tx.send(AppEvent::Lofi(LofiEvent::MediaKey(cmd)));
            }
            Ok(())
        },
    ))?;

    Ok(LofiSmtc { smtc, token })
}

fn map_button(btn: Button) -> Option<MediaCmd> {
    match btn {
        Button::Play => Some(MediaCmd::Play),
        Button::Pause => Some(MediaCmd::Pause),
        Button::Next => Some(MediaCmd::Next),
        Button::Stop => Some(MediaCmd::Stop),
        _ => None,
    }
}

fn update(
    smtc: &SystemMediaTransportControls,
    playing: bool,
    mood: LofiMood,
    tune: Option<&TuneInfo>,
) -> Result<()> {
    smtc.SetIsEnabled(true)?;
    smtc.SetPlaybackStatus(if playing {
        MediaPlaybackStatus::Playing
    } else {
        MediaPlaybackStatus::Paused
    })?;
    let updater = smtc.DisplayUpdater()?;
    updater.SetType(MediaPlaybackType::Music)?;
    let props = updater.MusicProperties()?;
    props.SetTitle(&HSTRING::from(media_title(mood)))?;
    props.SetArtist(&HSTRING::from(media_artist(tune)))?;
    updater.Update()?;
    Ok(())
}
