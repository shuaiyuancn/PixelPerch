# Privacy

Last changed: 9 December 2026. This is for PixelPerch from the Microsoft Store
and from GitHub.

**In short:** PixelPerch has no account, no advertising and no tracking. Its
maker, Rover1218, receives nothing about you. What the app keeps stays on your
PC.

## What the app uses on your PC

| What | What for | Kept |
|---|---|---|
| Your notifications, if Windows gives it access | to show them in the island | not saved |
| What plays on your PC | now playing on the closed island | not saved |
| Notes and reminders you write | to show them and remind you | until you delete them; reminders until a week after their time |
| The link of each calendar you follow | to show its events | until you remove it, always encrypted for your Windows account; the events are not saved |
| Files you put on the shelf | to drag them out again | only where they are, not the files |
| Claude Code session state and usage from hooks | to show live sessions in the Claude tab | title, folder, state, cost, context % and plan bars in `claude.json`; prompts and transcripts are never stored |
| Microphone and speaker audio, only when Listen is switched on (off at first; GitHub copy only) | to transcribe speech into daily Markdown logs | transcripts stay in `%USERPROFILE%\.pixelperch\transcripts\` up to 100 MB total; raw audio is not saved |

All of it is in the app's own data folder on your PC, and so are your settings.

In the copy from the Microsoft Store, text that is kept (notes, reminders, the
shelf and Claude session state) is encrypted for your Windows account. Settings
are an ordinary file in both copies.

## What goes online

| Service | When | What it gets |
|---|---|---|
| Your calendar's service (Google Calendar, Outlook, Todoist) | every half hour, once you pasted a calendar's link in Settings | a request for that calendar, by its link |
| Gmail and Google Calendar (through `gws`) | only while the Mail tab is open (on open and every 2 minutes), and when you click an action | inbox headers, calendar invitations, archive/trash changes and RSVP updates |
| Google Gemini | only the copy from GitHub: while Listen is switched on (off at first) and speech is detected | stereo audio segments for transcription, using your own `GEMINI_API_KEY` |
| GitHub | only the copy from GitHub: every ten minutes, with "Look for updates" on | a request for the newest version |

As with any website, these services see your internet address, and their own
privacy rules apply. Nothing is sold or given to anyone else.

Microsoft runs the Store and has
[its own privacy statement](https://privacy.microsoft.com/privacystatement). It
shows the maker of an app totals, such as how often it was installed or crashed,
but not who you are.

## What you can do

- Switch off any tab in **Settings, Tabs**. Notifications and Listen stop with
  theirs.
- Take back the access to notifications in Windows' Settings, under Privacy &
  security, Notifications.
- Delete single entries or everything in each tab, or delete the data folder.
- Uninstalling the copy from the Store deletes its data. The one from GitHub
  asks whether to.

## Questions

[Open an issue](https://github.com/Rover1218/PixelPerch/issues). Don't put
anything private in it: everyone can read it.
