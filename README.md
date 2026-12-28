<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/app-icon-dark.png">
    <img src="docs/images/app-icon-light.png" width="128" alt="The Margin app icon">
  </picture>
</p>

<h1 align="center">Margin</h1>

<p align="center">A calm meeting notepad for macOS. You write the notes, and Margin records, transcribes and saves each meeting as Markdown on your Mac.</p>

<p align="center">
  <a href="https://github.com/askysh/margin/releases/latest"><img src="https://img.shields.io/github/v/release/askysh/margin" alt="Latest release"></a>
  <a href="https://github.com/askysh/margin/actions/workflows/ci.yml"><img src="https://github.com/askysh/margin/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/macOS-14.4%2B%20Apple%20Silicon-lightgrey" alt="macOS 14.4 or later, Apple Silicon">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/askysh/margin" alt="License: MIT"></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/screenshot-dark.png">
    <img src="docs/images/screenshot-light.png" width="820" alt="A meeting in Margin: your notes on the left, the transcript with speaker names on the right">
  </picture>
</p>

## Why Margin

- **The notepad comes first.** You type notes in your own words while Margin records the
  call. The live transcript stays beside your notes, not in their place.
- **Everything runs on your Mac.** Transcription, speaker separation and voice recognition
  are local. Summaries and Ask are optional, and off until you choose an engine. A synced
  meetings folder, such as iCloud Drive, uploads the files that Margin saves in it.
- **Your meetings are plain Markdown.** Each meeting is a `.md` file with YAML frontmatter
  in a folder you choose. Obsidian, iCloud Drive and any text editor can read it.
- **It is built on [minutes-core](https://github.com/silverstein/minutes)** (MIT).
  minutes-core supplies the whisper transcription, pyannote diarization, voice recognition
  and Markdown output. Margin adds a new interface, a short setup and a working **Reset**.

## Install

```bash
brew install --cask askysh/tap/margin
```

Or download the DMG from the
[latest release](https://github.com/askysh/margin/releases/latest). The app is signed with
a Developer ID and notarized by Apple.

Margin needs an Apple Silicon Mac with macOS 14.4 or later. It updates itself: it
downloads a new version in the background and installs it when you restart or quit
Margin, never during a recording. Settings → Updates turns the automatic check off.

This page describes the Mac app. The Windows app is *Margin Notes*. It does the same, with
Ctrl in place of ⌘. It has no Apple Speech, and it cannot read the calendars that are only
in an app of the computer.

## What it does

- **Setup in six steps.** Each step has a default, so Return alone finishes setup:
  1. Your name.
  2. The meetings folder (`~/Documents/Meetings`, an Obsidian vault or any folder) and
     the model (Fast, Balanced or Best). The model download continues in the background.
  3. The Microphone and System Audio permissions, each with a one-line reason.
  4. Optional summaries.
  5. Optional calendars.
  6. The three ways to start a recording.
- **Recording.** *Record call* (⌘⇧R) records your microphone and the call audio. *Record
  in person* (⌘⇧I) records the microphone only.
  - The window hides, and a small recording chip shows the time at the right edge of the
    screen. Point at it for Stop and Notes. Stop needs two clicks. Click the chip to open
    the notes, and drag it up or down to move it. Settings → Recording turns the chip off.
  - The notepad has a live transcript beside it. In calls, live lines are marked
    You / Them.
  - The notepad view keeps the window narrow beside the call: View → Enter Notepad View
    (⌘⇧N), or the button right of the sidebar button. The same command puts the window
    back. A narrow window from a resize by hand is the notepad view too. The sidebar
    becomes a drawer (⌘\ hides it in a wide window), and a switch picks Notes or
    Transcript.
  - Margin transcribes the meeting in 2-minute pieces while it records, with every model.
    This leaves less to do after *Stop*. In a long call the work can fall behind, mostly
    with Best. Margin then keeps making pieces, oldest first, until *Stop*, and transcribes
    the rest after *Stop*. How much shorter the wait becomes is not measured on a real call
    yet. In nine calls of 30 minutes or more on a MacBook Air M4 with Margin 0.0.11, the
    pieces stopped in seven, and the wait after *Stop* was 13 to 104 minutes in those seven.
    Settings → Transcription → "Transcribe during the meeting" turns this off.
  - When your side of a call is not recorded, Margin says so within seconds. The finished
    meeting says which parts are missing.
  - A meeting shows when it started and stopped, and when it was ready after *Stop*.
  - After *Stop*, the meeting opens as soon as its transcript is ready. Speaker names and
    the summary fill in when they are done. Your notes stay editable the whole time.
  - Closing the window keeps Margin in the menu bar. Quitting during a recording saves
    the meeting first.
- **Add a recording.** Drop an audio file on the window, or choose *Add a recording* on
  Home or in the menu of the Record button. Margin takes m4a, mp3, wav, aac, Ogg and Opus
  files (`.opus`, `.ogg`, `.oga`), such as the voice notes of messaging apps. Margin copies
  the file and never changes the original. The meeting has the date of the recording.
  - A recording under 3 minutes becomes a Note: the words and the action items, with no
    speakers. *More* → *Turn into a meeting* makes a meeting with speakers from it, in the
    same folder.
  - **Phone recordings** (Settings, off by default) adds each new recording from a folder in
    iCloud Drive, Google Drive, OneDrive or Dropbox. The recording passes through that
    service, and Margin transcribes it on your computer.
- **The meeting.** Edit your notes and the title. Margin saves the notes into the file's
  `## Notes` section and keeps the frontmatter and other sections byte for byte. A title
  edit, a speaker rename or an action-item tick changes only the frontmatter keys it needs.
  Properties that Margin does not use, such as `aliases`, stay. *Summarize again* keeps
  them too, but can change the order of the keys that minutes-core writes. The file name
  does not change, so Obsidian links keep working.
  - **Copy** puts the summary, your notes, the transcript or the whole meeting on the
    clipboard as formatted text, for mail, chat and documents. An editor that takes only
    text gets Markdown.
  - **Action items** show as a checklist with owner and due date.
  - **Summarize again** replaces the summary and keeps your notes.
  - **Play** the recording, or click a time in the transcript to play from there.
- **Speaker names.** Click a speaker, type a name and choose *Rename everywhere*. Margin
  updates the transcript, the summary, action items, `attendees` and `speaker_map`.
  With "Recognize this voice" on, the next meeting labels that person by voice.
- **Library and search.** Meetings are grouped by Today, Yesterday, This week and month.
  Search covers titles, notes and transcripts. Click an attendee to list only the meetings
  with that person.
- **Home.** Home shows the meetings of today, or your last ones, and the next events of your
  calendars. Click the Margin logo in the sidebar or press ⌘⇧H to go there. Click a folder to
  see the same for that folder.
- **Folders.** Drag a meeting to a folder, right-click it, or click the folder on the
  meeting. Each folder has its own Claude account, or none, so work and personal meetings
  stay apart. A folder is a real folder on disk. You can also hide a meeting.
  Turn off *Show on the home page* in the settings of a folder to keep its meetings off Home.
- **Connect Claude.** In the settings of a folder, connect Claude Code or Claude Desktop.
  Claude can then list, search and read the meetings of that folder, so you do not copy them
  by hand. It cannot change them, and it cannot read another folder. With Claude Code, Margin
  uses the account of the folder. With Claude Desktop, whoever is signed in there can read
  it. What Claude reads leaves your computer. Claude on the web and on the phone cannot
  connect (D113).
- **Ask.** Click the bar at the bottom or press ⌘J to ask Claude about one meeting or all
  of them. Ask uses your own `claude` CLI and can only read the meetings folder. With
  folders, it reads one folder, with the account of that folder. Answers link to the meetings
  they used. Each meeting keeps its own conversation.
- **Menu bar.** The menu bar shows the elapsed time of a recording and the five newest
  meetings. An optional global shortcut, ⌃⌥⌘R, starts and stops a recording from any
  app. A banner offers to record when a call app such as Zoom, or a browser, starts to use
  the microphone.
- **Your calendars.** Off until you switch on *Start notes from my calendar* in Settings →
  Calendar, or add a calendar in setup. Add private links from Google, Outlook and others, and
  on a Mac the calendars of the Mac. When a call or a meeting with two or more
  people starts, a banner (and a notification, when the window is not in front) names it and
  offers *Record call*. The recording gets the title and the people, and it can go to the
  folder of its calendar. When you start a recording yourself, Margin asks "Is this…?" and one
  click does the same. Nothing records, and nothing is sorted, until you click.
- **Settings.** A page in the main window, opened with ⌘, the gear or the menu bar. A
  list of sections is on the left, and *Back* (or Esc) returns to where you were:
  - **General:** your name, the meetings folder, how long to keep audio, hiding Margin
    from screen sharing, open at login.
  - **Recording:** the microphone, stop after silence, call suggestions, the
    global shortcut, sounds and the recording chip.
  - **Calendar:** your calendars, their state, and the folder for the meetings of each.
  - **Phone recordings:** the folder that your phone saves recordings to.
  - **Transcription:** the model, transcribing during the meeting, the meeting language,
    speaker separation, and names and words to spell right.
  - **Summaries**, **Voices**, **Permissions**, **Integrations** (how to connect Claude to a
    folder), **Updates** and **About**.
- **Reset.** *Reset Margin…* under *Start over* clears settings, the processing queue,
  logs and state, then runs setup again.
  - "Keep my meetings", "Keep downloaded speech models" and "Keep recognized voices" are
    on by default.
  - To delete meetings you must type `delete`. Margin moves only the files it recognizes
    as meetings to the Trash, so a vault keeps its other notes.
  - Audio that was not processed goes to `failed-captures/` and is never deleted.
  - With folders, a Reset that keeps the meetings keeps the folders, with no Claude account
    until you choose one again.
- **Crash safety.** Notes typed during a recording are saved as you type. If Margin stops
  unexpectedly, the next launch shows them and resumes unfinished processing.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/settings-dark.png">
    <img src="docs/images/settings-light.png" width="720" alt="Settings in Margin: a list of sections on the left, and the Recording section with the microphone, stop after silence and call suggestions">
  </picture>
</p>

## Where your data lives

| What | Where |
|---|---|
| Meetings (`.md` and `.wav`) | the folder you chose, default `~/Documents/Meetings` |
| Audio, with *Keep audio on this Mac* on | `~/Library/Application Support/Margin/audio/` |
| Settings (minutes-core config) | `~/Library/Application Support/Margin/config.toml` |
| Models, jobs, logs, state | `~/Library/Application Support/Margin/state/` |
| Ask conversations | `~/Library/Application Support/Margin/state/chat/` |
| Logs | `~/Library/Application Support/Margin/state/logs/margin.log` and `margin-worker.log` |
| Voice profiles (shared) | `~/.minutes/voices.db` |

Margin does not read or write the upstream Minutes app's `~/.config/minutes` or
`~/.minutes`, except `voices.db`.

## Privacy

Audio, transcripts and notes stay on your Mac unless you turn on one of these, or unless
the meetings folder is in a synced folder, such as iCloud Drive or OneDrive:

- **Summaries.** The default is None. With **Claude**, Margin sends the transcript and
  your notes to your own `claude` CLI. With **Ollama**, it sends them to Ollama on your
  Mac.
- **Folders.** With folders, only the Claude account of a folder gets its meetings.
  Meetings in no folder, and hidden ones, go to no Claude account.
- **Connect Claude.** A Claude app that you connect to a folder sends what it reads of that
  folder to Anthropic, under its own account.
- **Ask.** Ask runs your own `claude` CLI. Claude gets the Read, Grep and Glob tools for
  the meetings folder only, or for one folder when you use folders. It cannot write files or
  run commands.
- **Your calendars.** Off by default. Margin asks each provider directly, every 5 minutes,
  and keeps the next 7 days on your computer. Links and keys are only in the Keychain or the
  Windows Credential Manager. The titles and names of a meeting that you record are part of the
  meeting. [PRIVACY.md](PRIVACY.md) says what Margin reads and how to remove it.

Margin also connects to the internet for two things. It downloads the speech and speaker
models from Hugging Face and GitHub. It checks GitHub for a new version of Margin, which
you can turn off in Settings → Updates. Margin has no account and sends no analytics.

[PRIVACY.md](PRIVACY.md) is the full privacy policy.

## Known limits

- **The live You / Them labels are an estimate.** Margin compares the loudness of your
  microphone and the call audio for each line. Real speaker names come after processing.
  In-person meetings show no live labels.
- **Call recordings are labeled by source first.** minutes-core labels lines
  `MICROPHONE` (you) and `SYSTEM` (the call). Margin shows them as You / Them, and you can
  rename them. All voices on the call side share one label unless diarization separates
  them.
- **Diarization quality is minutes-core's.** On synthetic test voices it found 3 speakers
  for 2.
- **Ollama models that think first, such as qwen3, time out.** minutes-core gives a
  summary 2 minutes and does not turn thinking off
  ([UPSTREAM-PATCHES.md](UPSTREAM-PATCHES.md) #3). Use a model without thinking (llama3.2,
  gemma3) or Claude. Margin's error message says this.
- **The System Audio permission check uses private macOS calls.** minutes-core has no
  check for this permission, so Margin loads `TCCAccessPreflight` and `TCCAccessRequest`,
  as Apple's AudioCap sample does. If Apple changes them, Margin shows "Open System
  Settings" in place of "Allow".
- **Voices are shared with the upstream Minutes app.** minutes-core always uses
  `~/.minutes/voices.db` ([UPSTREAM-PATCHES.md](UPSTREAM-PATCHES.md) #1).
- **Not yet in Margin:**
  - Reloading when another app changes a meeting file. The meeting view reloads when the
    window comes to the front.
  - Live partial transcripts. You see finished lines only, a few seconds behind.

## Development

Margin is Tauri v2 with a React UI in `src/` and Rust in `src-tauri/`.
[docs/development.md](docs/development.md) says how to build, run and test it, and how to
move to a new minutes-core. [docs/README.md](docs/README.md) is a map of the other docs.
Product and technical decisions are in [DECISIONS.md](DECISIONS.md).

## Contributing

Issues and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first.

For a bug, open the meeting in Margin, choose *More* → *Copy diagnostics*, and paste the text
into the issue. The text has no titles, no names and no file names.

The log file `margin.log`, in `~/Library/Application Support/Margin/state/logs/`, can help
too. It holds file names, and a file name holds the meeting title. Read it before you attach
it.

## Security

Report a vulnerability privately through
[GitHub security advisories](https://github.com/askysh/margin/security/advisories/new).
[SECURITY.md](SECURITY.md) says what counts.

## License

MIT, see [LICENSE](LICENSE). minutes-core is MIT licensed by its authors.
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) has the licenses of the other software in
the app.
