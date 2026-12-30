# PixelPerch: notes for coding agents and contributors

A Dynamic-Island-style notch and a taskbar replacement ("the dock") for
Windows 11. One Rust program of about 5 MB, no framework, no web view. The
[README](README.md) says what it does for people; this file says how it works
and what to watch out for. Keep it true: when you change something described
here, change it here too.

## Commands

```powershell
cargo test --quiet                      # all tests; about a second
cargo build --release                   # 1 to 4 minutes (LTO)
powershell -ExecutionPolicy Bypass -File scripts\install.ps1    # build, then install to .\app and start
python scripts\pictures.py              # draws docs\pictures again (needs Pillow)
python scripts\film.py                  # the README's film, link.png and dist\film.mp4 (needs ffmpeg too)
powershell -ExecutionPolicy Bypass -File scripts\store.ps1      # the Microsoft Store's package, into dist
```

- Rust 2024, `windows` crate 0.101, MSVC toolchain. `.cargo/config.toml` links
  the C runtime statically, so no redistributable is needed.
- `#[ignore]`d tests touch the real PC (they read windows, start Office or
  LibreOffice, play with the tray). Read one before running it. Those called
  `picture_...` only draw pictures and are safe.
- On the owner's PC, Rust is in `E:\Rust` and everything the build writes
  belongs on `E:`, never on `C:`. `install.ps1` sets this up.
  For cargo by hand, set:
  `RUSTUP_HOME=E:\Rust\rustup`, `CARGO_HOME=E:\Rust\cargo`,
  `TEMP` and `TMP` = `<repo>\.tmp`, and put `E:\Rust\cargo\bin` on `PATH`.
- `app\`, `.tmp\`, `dist\` and `target\` are not in git. `app\` is the owner's
  own installed copy, **with their settings and history in `app\data`**.

## How it is put together

**One UI thread, one `App`** (`src/app.rs`). It owns the config, graphics,
panels and tray icon, and reacts to window messages. Everything slow runs on a
thread from `net::spawn` (COM ready, multithreaded) and answers with an
`AppEvent` through `EventSender` (`src/events.rs`). Never block the UI thread.

**Drawing.** The glass, sizes and springs are Windows.UI.Composition visuals
(`src/render/island.rs`), animated by Windows itself: the app does no work per
frame. Content is drawn with Direct2D and DirectWrite through `Painter`
(`src/ui/painter.rs`), in DIPs, only when something changed. DIPs become pixels
through `config::effective_scale` (`monitor.scale * [general] scale / 100`,
80–150% in steps of 10, default 100) for the island, its popups, the dock and
the Settings window. While drawing,
panels push `HitRegion`s; clicks are matched against those.

**Thin line glow.** While the closed island is visible as `SizeClass::Slim`
(idle `"line"` or slim dodge over fullscreen/maximised windows), a dedicated
`SpriteVisual` (`line` in `render/island.rs`) paints the line's still colour or
runs a looping `ScalarKeyFrameAnimation` on `Opacity` inside
Windows.UI.Composition. `presence::line_state` chooses the state (Claude
waiting beats Listen transcribing; paused or off Listen is idle) and
`presence::line_look` maps it to `Theme`, `Still` or `Pulse` (3 s slow for
listening, 0.8 s fast for waiting, scaled by `[taskbar] speed` pace, and
respecting `render::glass_tint` when Transparency effects are off). State
changes update the visual through `App::update_line_glow` with `StopAnimation`,
`SetOpacity` and `at_once_scalar`, with no per-frame redraw; `TIMER_CLAUDE_TURN`
fires once to end the flash of a finished turn. Colours
are configured via `[island] line_colour` (unset keeps the theme),
`line_listening_colour` (`#FF3B30`) and `line_waiting_colour` (`#FF9500`), and
exposed as swatch rows in Settings, Appearance.

**Keeping the display awake.** While the island is visible, expanded
(`SizeClass::Expanded`) and the mouse pointer is over it, `App` holds the
monitor on by calling `SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED)`
on the UI thread, and releases it with `SetThreadExecutionState(ES_CONTINUOUS)`
as soon as the pointer leaves, or on collapse, pause, hide or quit.
`presence::keeps_display_on` decides the state and `App::display_awake` keeps
the Win32 call to state changes only. Islands held open without the pointer
(a panel's `holds_open`, a finger or a tab drag outside the island) do not hold
the display on.

**Panels.** Each tab implements `Panel` (`src/panels/mod.rs`): `draw`,
`on_open`, `on_close`, `on_action`, `on_event`, and more with defaults
(`on_press` and `on_press_move` for selecting text, `on_hover` for what the
wheel is over, `holds_open` while it has the keyboard). A tab costs nothing
while closed: what it needs starts in `on_open` and stops in `on_close`. Three
can work from the start: reminders are waited for (only while there are any),
Mail fetches the inbox every 3 minutes while its tab is switched on,
and Listen captures when `[listen] enabled = true`.
All end when their tab is switched off (`Drop`).

To add a tab: a variant in `PanelId` (names, title, glyph), a line in
`make_panel` (`app.rs`), its `Action` variant (`ui/hit.rs`), its place in
`PANELS` (`config/mod.rs`), a `picture_` test, and the README. People who have a
`panels` list of their own don't get a new tab from `PANELS`: add it to
`LATER_PANELS` and raise `PANELS_VERSION`, and it is added to their list once.
Settings lists every tab by itself.

What a tab keeps goes through `kept.rs`: a JSON file written whole or not at
all, and put aside as `.bad` when it can't be read. Text is typed into a
`Field` (one line) or a `TextBox` (several, with selection and undo).

**Global hotkeys** (`window/hotkeys.rs`, `window/snippet_keys.rs`,
`window/sendkeys.rs`). `[hotkeys]` in `config.toml` binds `volume` (key to
`0..=100`, default `f6 = 10`, `"shift+f6" = 30`, `f7 = 60`, `"shift+f7" = 80`),
`lofi` (default `"shift+f1"`), `listen` (default `"shift+f2"`), `snippets` (key
to text typed into the active window, empty by default) and `remap` (default
`insert = "ctrl+w"`, `capslock = "win+space"`). Empty values turn a group off,
duplicate keys across all five groups are config errors, and edits take effect
on reload (`App::update_hotkeys`).

Volume, Lofi, Listen and remap keys use `RegisterHotKey` with `MOD_NOREPEAT`.
`Hotkey::parse_remap_source` allows bare `capslock` for `remap` so Windows
intercepts it without toggling Caps Lock. Volume hotkeys run
`controls::audio::Audio::set_volume` on a `net::spawn` thread and post
`AppEvent::VolumeHotkey` to show `PopupKind::Volume`. The Lofi hotkey routes
`AppEvent::Lofi(LofiEvent::TogglePlayPause)` through `App::route_to_panels`,
reaching `LofiPanel` even while closed or never opened (syncing `[lofi]` config
first), and is omitted from registration when the Lofi tab is switched off. The
Listen hotkey routes `AppEvent::Listen(ListenEvent::ToggleEnabled)` the same
way (toggling `[listen] enabled`, showing a `PopupKind::Note` through
`take_popups`, and omitted when the Listen tab is off or in Store builds).
Registered keys already owned by another app are logged with `log::debug`,
retried via `TIMER_KEYS`, and reported once through `PopupKind::Error` while
the remaining keys stay active.

Snippets use a `WH_KEYBOARD_LL` hook on a dedicated thread
(`window/snippet_keys.rs`) because Windows holds most `Ctrl+Win` chords and
`RegisterHotKey` refuses them. The hook is installed only while at least one
snippet is configured, removed when snippets become empty or on quit, and
excluded from the "taken by another app" checks. Its callback reads only
thread-local state (updated via `WM_RELOAD_CHORDS` in the hook thread's
message loop), ignores `LLKHF_INJECTED` events, swallows a matching key down
(plus repeats and its key up) when held modifiers match exactly, and posts the
snippet's index as `WM_APP_SNIPPET` to the UI thread.

Snippets and remaps build `INPUT` sequences purely in `window/sendkeys.rs` and
call `SendInput` only in `sendkeys::send`: snippets release the trigger's held
modifiers first (masking Win/Alt with `VK 0xE8` before their key-ups so Start
does not open) and type UTF-16 `KEYEVENTF_UNICODE` units without re-pressing
modifiers; remaps press the target modifiers, tap the target key, mask Win with
`VK 0xE8` when present, and release the modifiers in reverse order. Snippet
text is never logged or included in errors or `Debug` output.

**Config.** `data\config.toml` next to the exe. Every key is optional, unknown
keys are reported, and edits take effect at once (`config/watch.rs`). Dropped
tab names in `panels` and their old config sections (`[music]`, `[search]`,
`[ai]`, `[todo]`, `[widgets]`, `[wallpaper]`, `[wallpapers]`, `[tools]`,
`[screenshots]`, `[taskmgr]`, `[screentime]`, `[clipboard]`, `[controls]`)
and `[general] updates` are ignored quietly. The Settings window only changes single keys in the text
(`settings/edit.rs`), so comments and order stay.

| Folder | What is in it |
|---|---|
| `app.rs`, `layout.rs`, `presence.rs`, `monitors.rs` | the island: sizes, when it hides, goes slim or opens, which screen |
| `window/` | the overlay window, tray icon, global hotkeys, keyboard hooks, watching other windows |
| `render/`, `ui/` | compositor visuals, devices, pictures; painter, tabs, text field, logos |
| `lofi/`, `claude/`, `listen/`, `calendar/` (with reminders), `mail/`, `notes/`, `shelf/`, `notifications/` | one per tab |
| `music/`, `search/`, `wallpaper/`, `taskmgr/`, `clipboard/`, `controls/` | shared helpers kept after dropping those tabs: GSMTC now-playing (`music/`), shell app list and Explorer reveal (`search/`), wallpaper colour sampling for the built-in `wallpaper` theme (`wallpaper/`), process and network counters (`taskmgr/`), DPAPI sealing, OLE drag-out, clipboard text/file reading and time helpers (`clipboard/`), audio, Wi-Fi, registry, system launch/keys and glyph helpers (`controls/`) |
| `popups/` | volume, brightness, Caps Lock and so on, and keeping Windows' own popups away |
| `preview/` | Space on a file in Explorer |
| `taskbar/` | the dock |
| `settings/` | the Settings window |
| `setup/` | installing, package identity, removing |
| `kept.rs`, `net.rs`, `log.rs`, `support.rs`, `autostart.rs` | small files in `data\`, web requests, debug output (never to disk), "this PC doesn't have that", starting with Windows |

Every file starts with a `//!` comment saying what it is for. Read that first.

## The dock

`src/taskbar/`. A thread-local `Host` on the UI thread owns a `Bar` per screen.

- **Speed** (`[taskbar] speed`): `IslandVisual::set_pace` scales its springs
  and fades; the bars get it from the config, popups from the thread-local
  `taskbar::pace()`, the zoom from `Lens::step(pace)`.

- **Hiding Windows' taskbar** (`explorer.rs`): it is set to auto-hide and its
  windows are hidden. What it was before goes into `data\taskbar-hidden.txt`
  *first*, so every way out can restore it: quitting, the next start, and the
  watchdog (`--watchdog <pid>`, a second copy of the exe that waits for the
  first to end). Never change this order. Explorer shows its bar again whenever
  it likes, so a hook (`Keeper`) hides it at once; it must end before `restore`.
- **Calling a tucked dock** (`tuck.rs`, `hide.rs`): its window is then a strip of
  2 px, at the bottom along the whole edge. The time runs from the first touch,
  never from the last move.
- **Space for maximised windows** (`workarea.rs`): set without announcing it.
  Explorer puts its own value back whenever it hears of a change, and the two
  would argue for ever.
- **Right-clicking the dock** (`buttons.rs`, `dock_lines`) also offers
  Settings, Pause notch, Restart and Quit, so the tray icon can be hidden
  (`general.show_tray_icon`, on by default; its menu stays while shown). It
  is visible whenever the dock is off, whatever the switch says: then it is
  the only way to Settings and Quit.
- **Tray icons** (`tray/`): our own `Shell_TrayWnd` window gets them first and
  passes everything on to Windows' taskbar. Icons of programs run as
  administrator never reach us, nor do those added while Windows' taskbar is in
  front of ours (at sign-in, when everything starts at once); `held.rs` adopts
  them. An adopted icon doesn't say where its clicks go, so until its app has
  answered `ask_silent` it is "silent": a click opens its program instead.
- **Apps that leave the taskbar and come back** (`tray/host.rs`): an app that
  goes to the tray calls `ITaskbarList::DeleteTab`, and later `AddTab`. Windows
  finds the taskbar for that through the `TaskbandHWND` property of the first
  `Shell_TrayWnd`, which is ours. Without Explorer's own value on it, `AddTab`
  fails, the window keeps its `ITaskList_Deleted` mark, and the app is missing
  from the dock until it is restarted. `AddTab` sends no message either, so the
  dock looks again half a second after a window has changed.
- **Re-entrancy**: menus and COM calls pump messages while `Host` is borrowed.
  Messages that come then are queued (`Deferred`). Keep to that pattern, or it
  panics, and a panic ends the app (`panic = "abort"`).
- **Pins** are imported from Windows once, then kept in the config.
- `[taskbar] preview = true` draws the dock over Windows' taskbar without
  hiding it. Use that to look at changes.
- **Icons on hover**: some apps ship another drawing for large sizes
  (DBeaver). The zoom takes the largest size with the dock icon's outline,
  else that icon made larger (`icons::zoom_pixels`); `audit_icon_sizes_match`
  checks every pin and window.

The island and dock must survive "minimise all" and "show desktop": while that
happens, the desktop briefly looks like a fullscreen window, so both look again
once the windows have settled (`window/foreground.rs`, `TIMER_SETTLE` in
`app.rs`, `taskbar/tuck.rs`).

## Setup and identity

There is **one exe with several jobs** (`src/setup/mod.rs`):

| Started as | Does |
|---|---|
| a name containing "setup", no arguments | the install window |
| `--install-to <dir>` | installs silently, without setting up notifications |
| `--uninstall` | copies itself to the temp folder and continues there as `--uninstall-from <dir>` |
| `--trust`, `--untrust` | as administrator: the certificate, nothing else |
| `--settings`, `--watchdog <pid>` | opens Settings; see "The dock" |
| `--claude-hook`, `--claude-status` | invoked by Claude Code hooks and status line; updates `data\claude.json`, wakes the running app, exits 0 |
| anything else | the app |

This fork has no updater and is installed with `scripts\install.ps1`.

Installing is per user: no administrator, an entry in `HKCU\...\Uninstall`, a
Start menu shortcut, and the Run entry the app itself writes at its start.

**Package identity** (`setup/identity.rs`). Reading notifications needs one. A
small signed package (`package\pixelperch.msix`) with an "external location"
gives it to the exe in its folder.

- Windows ends every process of a package when the package is removed. So the
  setup must not belong to it: as built, the manifest names a package that
  doesn't exist (`PixelPerch.SetupApp`), and installing writes the same bytes
  with `PixelPerch.Personal`. Both names have the same length on purpose.
- The certificate's key was destroyed after signing (`make-package.ps1`), so
  trusting it can't be abused. A new package therefore means a new certificate
  and one more administrator question for everybody. Avoid changing
  `package\content`.
- The setup runs in the downloads folder and asks for an administrator, so it
  loads DLLs only from System32 (`build.rs`, `setup::run`). Keep that.

## The Microsoft Store's copy

Live since 2026-12-08: https://apps.microsoft.com/detail/9P2959VB9726. A new
version is a GitHub release and one upload there (Partner Center, **Start
update**, Packages), which only the owner can do.

`cargo --features store`, built and packed by `scripts\store.ps1` into
`dist\PixelPerch-Store-<version>.msix`. It is unsigned: the Store signs it. What
to fill in there is in `package\store\listing.md`; its pictures come from
`python scripts\pictures.py store`. `src/store.rs` is the only new module;
everywhere else, look for `STORE`. What is different, and why:

- **No setup, no updater, no certificate.** Windows installs, updates and
  removes it, and the package itself gives the identity. `build.rs` leaves the
  `<msix>` line out of the manifest.
- **Files** are in the package's local folder, as its own folder is read-only.
  Text is sealed for the Windows account (`kept.rs`): Store policy 10.5.4 asks
  for encryption.
- **Starting with Windows** is the manifest's `startupTask`, not a Run entry.
- **Registry values are written by Windows' reg.exe** (`controls/registry.rs`).
  What a packaged app writes itself goes to a private registry that Windows
  never reads. A process from outside the package doesn't have that, but our own
  exe always belongs to the package, however it is started.
- **It is told before it is removed or updated**: `WM_ENDSESSION` with
  `ENDSESSION_CLOSEAPP`. Then it quits and gives Windows' taskbar back
  (`is_being_closed`). The watchdog can't: Windows ends it too. After an update
  Windows opens the app again (`come_back_after_updates`).

It has its own target folder, so it can't end up in a release. Run the tests in
both variants. When `PRIVACY.md` stops being true, change it: the Store links to
it.

## Decisions already made

- **Light above all.** No background polling beyond Mail's inbox check (every 3
  minutes, chosen by the owner) and the cursor check of the
  closed island; no web view, few dependencies. `scripts\measure.ps1` measures;
  results go into `docs\footprint.md`.
- **All data next to the exe**, in `data\`, with limits on its size. One
  exception chosen by the owner: Listen transcripts go to
  `%USERPROFILE%\.pixelperch\transcripts\YYYY-MM-DD.md` (capped at 100 MB
  total). Listen has no dictation, hotkey or vocabulary file, and is left out
  of the Store build (`--features store`).
- **Nothing goes online unasked.** New services need a row in the README's "What goes online".
- **No features that drive other apps' windows.** A tab with mute and end
  buttons for calls was built and taken out again: it broke with every update
  of the apps. Snap zones and a colour picker were declined too.
- **The shelf never copies, moves or deletes files itself.** It keeps paths. What
  it is given is never taken as a move; dragged out, the target copies, or
  moves when the user has chosen that.
- **It has to work on every PC**: other drives, screens, scales, languages, no
  battery, no microphone. Missing things are greyed out or left out
  (`support.rs`).
- Don't take code or layouts from other notch apps; several have licences that
  forbid it.
- **Also declined:** progress bars on dock icons (#13), an app drawer, our own
  Start or Search, one switch to hide all Windows banners (#24), and anything
  built on undocumented Windows parts that break with updates.
- **New popups start off** (Wi-Fi, a Bluetooth device going away): sleep and
  wake would otherwise show them every time.
- **Contributors' PRs are run locally and tried by the owner before merging.**
  A Calculator tab (#77) and Tidy desktop (#52) stay open until users ask:
  the tab row is full enough, and Windows and Search already cover sums.
- **Declined in December 2026:** hover previews on the real desktop (Aero Peek,
  #75), more dock shortcuts and a default tab (#105: they make it messy), a
  Fences-style organiser (#106), Windows 10 (#111), and starting before
  Windows' own startup list (#109: it needs administrator rights). Files in
  `package\` that sign or pack never come from a pull request.
- **Welcome as pull requests:** jump lists (discussion #101: the documented
  `IApplicationDocumentLists` where it goes, the files read only on a
  right-click, and no section at all when one can't be read) and previews
  through Windows' own preview handlers, out of process (#117).

## Style

- Comments and texts are short, plain English that says *why*. Test names are
  sentences about behaviour (`a_running_program_can_be_replaced`).
- Work out positions and decisions in pure functions and test those; keep the
  Win32 part thin.
- Errors are handled or logged with `log::debug`; user-facing ones are one
  short sentence without codes.
- Commits: `feat:`, `fix:`, `docs:`, `test:`, `chore:`, `refactor:`, `build:`.
- Some files have CRLF line endings, some LF. Keep what the file has.

## Looking at the result

`painter::shot` draws without a window. `shot::take` and `shot::clear` write
raw BGRA pictures into the folder named in `NP_SHOTS`; `shot::tab` draws a whole
tab, `shot::landscape` and `shot::app_icon` stand in for real pictures. This is
the safest way to check a change, and the README's pictures are made like this.
Never put real content of anybody's PC into pictures, tests or logs.

Draw a changed tab at the usual width and at the narrowest one (`NP_WIDTH=520`,
`layout::OPEN_WIDTH_MIN`), and with long values. A hanging island's contents are
narrower than `expanded_w`: its shoulders take 12 on each side.

When trying things in the running app on somebody's PC:

- Check first that no fullscreen game or call is going on.
- Put back the pointer, the clipboard and `config.toml`. Don't print the
  clipboard, window titles or network names.
- Don't switch the microphone, Wi-Fi, Bluetooth or display mode. Don't close or
  move windows that aren't ours.
- Don't turn the dock on or off for the user, and ask before restarting
  Explorer.

## Pitfalls that cost time before

- Setting a composition property plainly is ignored while a spring still runs on
  it (nearly a second), even after `StopAnimation`. Put things in place with
  `at_once2`/`at_once3` (`render/island.rs`), and set the plain value too: a
  spring started right after starts from the plain value, not the key frame.
  The ignored `live_highlight_*` and `live_shape_*` tests there show a small
  window and read its pixels.
- Bash heredocs here drop a backslash before `,`, `;` and `u` in some scripts:
  write code with backslashes through the editor, not `cat <<EOF` or `python -c`.
- A popup pushed while the island is open, hidden or paused is dropped. One that
  must be seen says so in `PopupKind::can_wait` and is shown afterwards.
- A character outside the basic plane (an emoji) comes as two `WM_CHAR`s;
  `app.rs` joins them.
- Explorer moves dragged files itself and then reports that nothing was done. It
  moves to another drive only when the preferred drop effect says so
  (`clipboard/dragout.rs`).
- Names in a program's version resource may come with a wrong length; they end at
  the first zero (`first_string` in `taskmgr/sys.rs`).
- `WM_CLOSE` to the app's windows is not "quit". `WM_APP_QUIT` is.
- A running exe can be renamed but not deleted. Updating relies on that;
  `pixelperch.old` is removed at the next start.
- The text painter centres vertically in its rectangle. Give text only the
  height of the lines it needs.
- Text on a composition surface must sit at whole pixels, or it shakes from one
  redraw to the next (`place` in `painter.rs`).
- Windows' "Transparency effects" may be off. Then there is no blur, and a
  denser tint is used (`render::glass_tint`).
- `SHGetFileInfo`-style icon bitmaps may have plain instead of premultiplied
  alpha; `render/image.rs` fixes that.
- In PowerShell 5.1, `$null` for a string parameter of a P/Invoke becomes "".
  Use `[NullString]::Value`.
- `Remove-Item -DeleteKey` works only with a literal `Cert:\` path, not through
  the pipeline.

## Calendars by link

`calendar/ics.rs` reads iCalendar files (repeats by the `rrule` crate; zones by
chrono-tz, Outlook's Windows names through Windows' ICU); `calendar/feeds.rs`
keeps the links sealed with DPAPI in `data\calendars.json`, fetches every 30
minutes on its own thread and holds the events in memory only. The secret link
is never logged or shown. Settings' page is `settings/calendars.rs`.

## Mail through gws

`mail/gws.rs` locates `gws.exe` (optional `[mail] gws` config key, else `PATH`
and npm global `gws.cmd` sibling `node_modules\@googleworkspace\cli\bin\gws.exe`)
and runs it with `CREATE_NO_WINDOW` on `net::spawn` threads, parsing stdout JSON
only. `mail/parse.rs` parses Gmail messages, extracts RFC 5545 `UID`s from
`text/calendar` parts or `.ics` attachments, and builds Calendar `attendees`
patch bodies. A `gws` call that takes over a minute is ended. `mail/panel.rs`
fetches the latest 20 `in:inbox` messages at start and every 3 minutes, with the
tab open or closed, and stops when the tab is switched off (`Drop`). Opening the
tab fetches only when the list is older than that or the last try failed. Parsed
messages and invite lookups are cached in memory in the worker loop, so each
refresh lists `in:inbox` and `in:inbox is:unread` and only fetches new ids.
Subjects, senders, addresses, and message bodies are never logged.

## Lofi

`src/lofi/` bundles a procedural lofi engine copied from `lofi-tray`
(`lofi/sound/`, pure Rust, no network or samples). Nothing runs and no audio
device is opened until the user clicks Play. Then `LofiPlayer` (`lofi/audio.rs`)
spawns one `lofi-audio` thread that renders 32 kHz stereo PCM into four
`waveOut` buffers (`Win32::Media::Audio`) and sends tune updates or device-loss
notices to the UI thread as `AppEvent::Lofi`. Closing the tab keeps playback
going; pausing fades out, closes the `waveOut` device and parks the thread on a
Win32 event at zero CPU; unplugging the output device pauses cleanly with a
short message. While playing or paused, `LofiSmtc` (`lofi/smtc.rs`) registers
`SystemMediaTransportControls` on the overlay `HWND` so media keys and the
closed island's now-playing display follow play, pause, next and stop; stopping
tears down both the thread and SMTC. Settings live under `[lofi]` in `config.toml`.

## Listen

`src/listen/` ports Buddy's passive dual-channel transcriber without dictation.
It is omitted from the Microsoft Store build (`STORE` / `--features store`),
where `capture.rs` is not compiled and `PanelId::Listen` is filtered out of
both `panel_ids` and Settings.

- `[listen]` in `config.toml` holds `enabled` (false by default), `model`
  (`gemini-transcribe-1`), `microphone` and `speaker` (empty follows the
  Windows default; a pinned device falls back to the default while unplugged).
- The API key comes only from the `GEMINI_API_KEY` environment variable. Without
  it, nothing is captured and the tab states that in one sentence.
- While `[listen] enabled` is true and not paused, `CaptureWorker`
  (`listen/capture.rs`) runs on one `net::spawn` thread from startup whether the
  tab is open or closed, and stops on `Drop` or when switched off. It drains
  shared-mode WASAPI microphone and speaker-loopback streams (`IAudioClient`,
  `IAudioCaptureClient`), resamples both to 16 kHz stereo (`listen/mixer.rs`:
  left = mic / "Me", right = loopback / "Others"), runs the 30 ms frame RMS/ZCR
  VAD and 60 s sliding window with 3 s overlap (`listen/vad.rs`), and dispatches
  speech windows to Gemini `v1beta` (`listen/gemini.rs`) on bounded `net::spawn`
  upload threads. Switching Listen off or pausing drains and closes both
  streams immediately and flushes any buffered partial window with new speech
  after the already-sent overlap (`Segmenter::flush`), without counting against
  `MAX_PENDING_UPLOADS`.
- Diarized turns are attributed to `Me`, `Others`, `Others (spk:N)` or
  `Speaker N` from channel RMS energy between each turn's word times (so
  `wordTimestamp` must stay on in the request) and appended in Buddy's Markdown format to
  `%USERPROFILE%\.pixelperch\transcripts\YYYY-MM-DD.md` (`listen/transcript.rs`),
  pruning the oldest day files past 100 MB. Audio, transcript text, device names
  and API keys are never logged.

## Claude sessions

`src/claude/` tracks live Claude Code sessions using only documented hooks
(`SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PermissionRequest`,
`Notification`, `Stop`, `SessionEnd`) and the documented `statusLine` command —
never `~/.claude/sessions` or transcripts.

- `--claude-hook` and `--claude-status` run at the very start of `main.rs`,
  before config, COM or UI initialisation, always exit 0, and ignore malformed
  stdin. Writes to `data\claude.json` are serialised by a bounded named mutex
  (`Local\PixelPerch.Claude.Store`) and go through `kept.rs`. Only session id,
  title, folder name, state, timestamps, cost, context %, model and plan
  rate-limit windows are kept; prompts, messages, tool inputs and transcript
  paths are never stored or logged.
- After saving, the hook process posts `WM_APP_CLAUDE` to `PixelPerchOverlay`
  so the running app updates at once with no polling and pushes a
  `PopupKind::ClaudeWaiting` popup (which obeys `PopupKind::can_wait`, on by
  default via `[claude] popup`) when a session transitions to waiting.
- A finished turn (`Stop`) stays `Done` without a popup, but makes the thin line
  flash until the user replies, for at most 10 minutes (`turn_ended_at`,
  `your_turn_until`). Turns that only wait for Claude's own agents don't count.
- The Claude desktop app runs the hooks but was never seen to run `statusLine`
  (December 2026). Cost, context % and plan bars therefore come only from
  sessions in a terminal.
- Connecting (`claude/settings.rs`) backs up `~/.claude/settings.json`
  (respecting `CLAUDE_CONFIG_DIR`) to `settings.json.pixelperch.bak`, merges
  exec-form async hooks (`command` + `args: ["--claude-hook"]`) and a
  `statusLine` command using forward slashes, refuses if a non-PixelPerch
  `statusLine` is already set, and removes only what it added on Disconnect.
- **Opening a session:** Claude Code has no documented deep link to focus an
  active session by ID (`claude-cli://open` and `claude://code/new` only open
  new sessions, and `claude --desktop --resume` does not move an active
  session). Clicking a session brings the Claude desktop app window forward
  (or a matching Claude terminal window if Desktop isn't open, else launches
  Claude Desktop).

## Where it stands

**This fork is a private tool.** Since 2026-12-15 it is built for its owner's
own PC only: it is never merged back into the original repository, never
released on GitHub and never sent to the Microsoft Store. Install it with
`scripts\install.ps1`; don't open pull requests upstream.

The owner's list of features is complete as of 1.1.3. They asked for no further
suggestions: fix what is reported, and build something new only when asked.
Since then, work follows GitHub issues: each fix is its own commit naming the
issue, the issue is closed with "coming in the next update", and releases
gather several days of fixes.

Latest release: 1.2.10 (2026-12-15). Next, first of all: a reported crash when
the dock goes from the top back to the bottom, then the Show desktop strip,
which is small and hard to hit (both #108). The wiki is a git repository of its
own (`PixelPerch.wiki.git`); when the README or a decision changes, so does it.

## Not proven yet

- An update of the Store's copy through the Store.
- Two screens with different scales have only been tested as logic.
- Converting while the user's own Office is open, and icons of administrator
  programs that identify themselves only by GUID.
- Windows on ARM: the x64 build should run emulated; nobody has tried.

## Agent skills

### Issue tracker

GitHub Issues on this fork, shuaiyuancn/PixelPerch, never the upstream repo. See `docs/agents/issue-tracker.md`.

### Triage labels

The five default roles, each label named for its role. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: `GLOSSARY.md` and `docs/adr/` at the root, made when first needed. See `docs/agents/domain.md`.
