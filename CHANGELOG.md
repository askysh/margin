# Changelog

All notable changes to Margin are in this file. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). Decision numbers (D1, D2 and so
on) point to [DECISIONS.md](DECISIONS.md).

## [0.0.13] - Unreleased

### Added

- *Summaries finish by themselves.* A meeting whose summary failed, or never ran, gets one in
  the background: Margin tries again 10 minutes later and an hour after that, one meeting at
  a time, only while it is not recording or transcribing (D118).
- *Screenshots of a call are on by default.* During a call, Margin saves a picture of the
  call or browser window when its content changes and reads its text into the meeting, as
  Granola does. macOS asks for Screen Recording at your first call. Turn it off in Settings
  (D119).
- *Search by meaning* in Settings → Knowledge: search also finds meetings that say the same
  thing in other words, ranked together with word matches. Off by default. The model
  (about 310 MB) downloads only when you click Download. It needs a helper that release
  builds do not have yet (D115, D116).
- Settings → Knowledge → Review: facts that Margin is not sure of wait for Accept, Edit or
  Reject before they go into the wiki, and names that may be one person can be merged on a
  click (D114).
- *Keep audio on this Mac* in Settings → General: when a meeting is ready, its audio moves
  out of the meetings folder, so Google Drive or iCloud gets only the transcript and
  notes. The meeting still plays it, and *Keep audio* still applies. Off by default (D113).
- A conflict copy from your sync app (`Plan (1).md` beside `Plan.md`) is marked in the
  library. The meeting compares both versions and keeps the one you pick. The other goes
  to the Trash (D112).
- A meeting that another app changes (Obsidian, Google Drive, iCloud) shows the change at
  once. With unsaved notes, Margin asks "Changed on disk. Reload?" and saves nothing until
  you answer (D111).
- Settings → Summaries shows whether the Ollama model is downloaded, ready or loaded, and
  downloads it on a click. Margin asks Ollama to keep the model in memory for 30 minutes
  after each use, so the next summary starts at once (D110).
- *Answer without thinking first* in Settings → Summaries, for Ollama. Models such as
  qwen3 now finish a summary inside the 2-minute limit. On by default (D69).
- *Speaker model* in Settings → Transcription: *Better* tells similar voices apart. In a
  test with four people it found all four and gave a third as many wrong speaker labels,
  and it takes about 7 minutes per hour of meeting instead of 2. Choosing it downloads its
  32 MB set at once (D72).
- Settings → Knowledge: keep core's knowledge wiki after each meeting, with the meeting's
  people and, when Margin writes a summary, its decisions and action items. No model
  writes the wiki. A meeting whose summary fails still goes in, without the summary's
  decisions and action items. Also a command to run after each meeting, with *Use Margin
  Desk*, which quotes the paths of Node and Margin Desk (D70).
- The last setup step says that Margin Desk is in Settings → Knowledge (D74).
- A Hindi + English model for Hindi-heavy calls, from a file you add: `ggml-hinglish.bin`
  in the models folder. Margin refuses it until the file is there and complete. While it is
  selected, meetings are transcribed as Hindi, and transcribing during the meeting is off.
  When the file goes missing or breaks, core uses another installed model with your earlier
  language, and Margin says so at Start and when the meeting is ready (D81, D83).
- Settings → Transcription and setup add the Hindi + English model with a file chooser.
  Margin checks the file, copies it into the models folder, and shows whether it is added,
  ready or not a whole model (D104).
- Hold and Resume on the recording chip, in the live view and in the menu bar. Nothing is
  recorded while on hold, and the note lists each hold under *Held* with its clock times
  (D105).
- Mute your microphone during a call, from the chip, the live view or the menu bar. The
  call audio is still recorded, and the silent-microphone warning stays quiet while you
  are muted (D106).
- Snap the shared screen from the chip or the live view. The image and its text go in the
  note under *Screens*, and the images sit in a folder beside the meeting file. *Snap the
  shared screen when it changes* in Settings → Recording does it by itself, at most every
  20 seconds. Off by default. Margin asks for Screen Recording on the first snap, and
  Settings → Permissions shows it (D107, D108).

### Changed

- The live view's warning about a silent microphone offers *Change microphone*, which opens
  Settings → Recording. During a recording, Settings opens on Recording, and the toolbar
  says *Recording* beside the timer while Settings is open (D68).
- The calendar banner closes when the event is 5 minutes old.
- Setup and Settings say that ⌘⇧R works in Margin, and that a shortcut in Settings starts
  a recording from any app (D74). Settings → Recording says that Google calendars work once
  they are added in System Settings → Internet Accounts.
- In a narrow window, Settings keeps the section names while they fit. Below 560 px it
  shows the icons, each with its name as a tooltip.
- In Settings, an error shows at the top, away from the control that caused it. It goes
  away when that setting saves, or when you move to another view or section, and after 6 s
  in place of 9 s.
- Setup keeps its header in the same place on each step.
- The Claude choice for summaries says *Claude Code (found)* and shows the path as a tooltip.
- The speaker rename field says "Type the person's name", and the app writes "recognize"
  and "labeling".
- The download says *Models ready*, or which models it still downloads. Record says which
  models Margin is still getting (D72).
- A text in Settings that Margin refuses stays in its box, marked invalid, with the reason
  under it, instead of being cleared (D75).
- Margin builds a patched copy of minutes-core v0.34.2, kept in `vendor/minutes-core`. The
  patches add the settings that the Hindi + English model and the meeting chunk settings
  need, each off unless Margin turns it on. Settings → About says "v0.34.2 + Margin
  patches" (D80).

### Fixed

- Fixed: a meeting is split into at most 10 speakers (fewer when the calendar lists fewer
  attendees); three meetings had been split into 15, 28 and 35 (D120).
- Fixed: the log no longer fills with the "calendar access not granted" warning; it says so
  once an hour (core patch #40).
- A long meeting's summary with Ollama no longer fails when one part takes longer than 2
  minutes: each part may take 10 minutes and is asked for again up to 3 times (D118).
- Summaries made with Ollama no longer lose part of a long meeting: Margin asks Ollama for
  a 16384-token window instead of its default 4096, which cut each part of the transcript
  short without saying so (D117).
- A microphone that stops delivering sound during a call, or sends only silence, is
  restarted, also when the silent-microphone warning shows. Seen with a Bluetooth headset
  (D109).
- Search excerpts no longer show `**`, `__` and backticks.
- The ruling of the notes now sits under each line of text, also under the placeholder.
- Lines that Whisper makes up on silence or noise are removed from a new meeting's
  transcript before its summary: "Thanks for watching", "Продолжение следует...", subtitle
  credits, and its own prompt read back ("Preserve spelling exactly when heard"). Each
  removed line is kept in a hidden `.<meeting>.scrubbed.txt` beside the meeting, and Delete
  takes that file too. A silence phrase goes only when it is the whole line, so "Thank you
  for listening, any questions?" stays. A line in another script goes only when it is the
  one short stray line of a longer meeting, and Indic scripts never go (D71, D90).
- A recording with nothing real left is marked *no speech*, and an untitled one is named
  "No speech recorded", instead of getting an invented title and summary (D91).
- A meeting that finished while Margin was closed is cleaned and summarized at the next
  launch. Meetings that were already done are never rewritten (D90).
- Meeting titles no longer end with "...": a title that core cut is cut at a word. A
  meeting named from the first words spoken is renamed by its first summary, unless it came
  from your calendar. *Summarize* and *Summarize again* never rename a meeting (D92).
- The summary prompt now asks the model not to open with "Here is a summary" or close with
  an offer (D94).

## [0.0.12] - 2026-11-30

### Added

- *Start notes from my calendar*, in Settings → Recording and on the last setup step, off
  by default, macOS only. When you switch it on, macOS asks for Calendars access first.
  When a meeting with a call link or two or more attendees starts, a banner and a
  notification offer *Start notes*. It records the call under the event's title and opens
  the call link. A meeting with no typed title takes the event's title. Transcribing
  during the meeting keeps working with the calendar on (D67, D74).
- During a call, the live view and the recording chip warn when Margin has not heard the
  other side for a long time while you speak, and when no audio comes in at all. A
  notification comes when no audio comes in, and when the other side was never heard. It
  does not come when the other side was heard and then falls silent (D99).
- A meeting says so when the other side of the call was not recorded, or was silent for a
  part of it.
- The live view and the recording chip warn when your microphone gives almost no sound 30 s
  into a recording, in a call and in person. One notification comes with it. The warning
  goes away when the microphone is heard (D68).
- The processing view says that Margin keeps the Mac awake until the transcript is done,
  and that closing the lid pauses it. When the wait is long, it says why: how much audio
  was left to transcribe at *Stop*, and how long the Mac was asleep (D97, D98).
- A finished meeting has *Details*: the model, the audio, what rolling transcription did,
  and the time of each step. *More* → *Copy diagnostics* copies these facts as text, with
  no title, names or file names (D98, #30).
- The live view says when transcribing during the meeting is more than 4 minutes behind,
  or has stopped.
- Setup and Settings say when the meetings folder is in iCloud Drive, also through the
  "Desktop & Documents Folders" setting of iCloud. The meetings and their audio then leave
  the Mac. The README and the privacy notice now say so (D101, FIELD-1).
- When a search finds nothing, Margin tries the closest word in your meetings, for example
  "warranty" for "warrnty". The sidebar says which spelling it used (D79, D93).

### Changed

- Margin now uses minutes-core v0.34.2. These changes come from upstream and are not tested
  in Margin. Echo suppression is on by default: in a call without headphones, a microphone
  line that almost repeats the other side's line at the same time is dropped from the
  transcript. A device switch in a call keeps the audio of both sides. A retry after a
  failure continues where the transcript stopped. Transcripts can differ from earlier
  versions in punctuation and line breaks. On audio that mixes Hindi and English, more of
  the Hindi can come out as English text (D102).
- Transcribe during the meeting works with the new core: core takes each piece, and
  transcribes only the audio after the last piece. A piece now ends where core's own plan
  cuts the audio, and it can be longer than 2 minutes when one side of a call speaks
  little. On a synthetic call of 8 minutes in Hindi and English, core took 6 of 6 pieces,
  and the transcript was ready 25 s after *Stop*. The speed on a real call is not measured
  (D102).
- Margin loads the transcription model once for a meeting, not for each piece. The model
  stays in memory from the first piece until *Stop*. The memory use is not measured (D102).
- Settings shows the minutes-core version that Margin was built with.
- When core did not take a piece, a meeting's *Details* give the reason as one of a few
  fixed labels, not as core's own text (D98, D102).
- Ask says that it always uses Claude Code, whatever the summary engine is. When Claude is
  not ready, the Ask box is off and says "Sign in to Claude to ask" (D77).
- A speaker that core could not match shows as *Unknown speaker* with the dashed chip of an
  unnamed speaker. The file keeps `UNKNOWN` (D76).
- Placeholder text and the chip of an unnamed speaker have more contrast. They meet WCAG AA
  in the light and the dark theme.
- Paths show `~` for a home folder outside `/Users`, such as `/home/<name>` or
  `C:\Users\<name>`. A folder such as `/Users/username` is no longer shown as `~name` when the
  home is `/Users/user` (D78).

### Fixed

- A summary no longer starts with a line such as "Here is a summary of the meeting" or ends
  with an offer such as "Let me know if...". Margin removes these lines after each summary
  and changes nothing else in the file (D94).
- Notes that you type after you close Settings during a recording go into the notes again.
  Before, the notes lost the keyboard, and the words went nowhere. A key that you press
  when nothing has the focus now goes to the notes. The caret starts at the end of notes
  that are already there (D73).
- A code fence typed in your notes no longer deletes the transcript from the meeting file.
  Before, the second autosave after an unclosed fence removed everything after the notes.
  Margin now refuses a notes save that would change any other part of the file, and says
  so.
- A title edit, a speaker rename and an action-item tick keep the frontmatter properties
  that Margin does not use, such as `aliases`, `cssclasses` or `audio_retention: pinned`,
  with their order and comments. *Summarize again* puts those properties back too.
- Transcribe during the meeting no longer stops for the rest of a meeting when it falls
  behind. It keeps making pieces, oldest first, from the audio on disk, until you press
  *Stop*. It stops early only when something fails, and it records why. How much this
  shortens the wait after *Stop* in a real call is not measured yet (D95, #27).
- A title that you type or change during a meeting no longer makes Margin transcribe the
  earlier part of the meeting again after *Stop*. A title that you type in about the first
  two minutes names the meeting file, as before. A title that you type or change later
  still becomes the title of the meeting. The file keeps the name from the title at that
  moment, or from the first words of the transcript when there was no title then (D96,
  #29).
- The Mac no longer goes to idle sleep while Margin transcribes a meeting after *Stop*.
  The display can still sleep. A closed lid still sleeps the Mac and pauses the work (D97,
  #28).
- A meeting that fails to process stays in the sidebar until you choose *Try again* or
  *Dismiss*. The failure notification opens it (D100).
- A recording that stops on its own, for example when a device fails, now sends a
  notification with the reason and shows the window. Before, the news showed only in the
  window, which is hidden during a recording.
- `margin.log` no longer grows without end. When Margin starts, it moves a log larger than
  5 MB aside and keeps three older files. The log can grow past 5 MB while Margin runs.
  Only your account can read these files (D100).

## [0.0.11] - 2026-11-17

### Added

- Margin Notes for Windows, a first build: record a meeting in the room, and get the
  transcript and the meeting file. It uses the graphics card for the transcript, and
  needs Windows 11. *Use the graphics card* in Settings → Transcription turns that off.
  Setup and Settings say when the meetings folder is in OneDrive. It cannot record a
  call yet (D61, D62, D63).
- `MarginNotes-setup-<version>.exe`, an installer for Windows. The copy that it installs
  updates itself, as the Mac app does. The installer is not signed, so Windows SmartScreen
  warns at the first install: select *More info*, then *Run anyway* (D65, D66).
- [PRIVACY.md](PRIVACY.md), the privacy policy.

## [0.0.10] - 2026-11-11

### Added

- View → "Enter Notepad View" (⌘⇧N), a button in the title row and "Open as Notepad" in
  the menu bar make the window narrow, beside your call. The same menu item or button
  puts the window back at its earlier size and place (D57).
- A meeting shows when the recording started and stopped, for example "11:31 AM –
  12:24 PM", and when it was ready, for example "Ready at 3:00 PM • 2h 36m after Stop".
  An older meeting without these times shows the start time as before (D58).
- While a meeting is processing, its page shows when you pressed Stop and how long ago
  that was (D58).

### Fixed

- The traffic lights, the sidebar button, Record call and Settings now sit on one line
  in the title row (D57).
- The meeting header uses one kind of separator, and a wrapped line no longer ends in a
  separator.
- The sidebar shows "9:00 AM · 32m" with a space on both sides of the dot.
- Notes on the processing page no longer show a rule above the first line.
- A meeting longer than 99 minutes shows every transcript line after 99:59 as its own
  line. Before, those lines joined the line before them.
- Move to Trash and Reset now also move the hidden backups that "Summarize again" keeps
  beside a meeting. Each one is a full copy of the meeting (D10).
- A failed Summarize no longer leaves "Summarizing…" on the meeting.
- Notes no longer change under the caret after a save. Before, the meeting view could
  replace them with the saved copy, without the spaces at the end, and move the caret.
- Action items cannot be ticked while Margin writes the summary. Before, a tick at that
  moment could land on another item of the new summary.
- Notes typed in a meeting whose processing failed after the transcript was saved now
  go into the meeting file too. Before, they stayed in a draft that Reset deleted.
- Notes typed while Margin writes a summary are kept when you quit. They wait in a
  draft and go into the meeting when the summary ends, or at the next launch (D40).
- "Restart to update" asks first while a meeting is still transcribing, as Quit does
  (D55).
- After Settings refuses a change, later changes save again. Before, each later save
  sent the refused change too and failed.
- Notes with a code block that holds a `## ` line no longer repeat their text at each
  save.
- The audio player no longer says the recording can't be played after two quick clicks
  on transcript times.
- The notes box grows when the window gets narrower, so the end of the notes is no
  longer cut off.
- A long meeting title in the sidebar ends in "…" in place of a hard cut.
- A summary heading with a Unicode line separator no longer freezes the window.
- Copy, More and the Record menu close each other, so only one is open at a time. Esc
  closes the Record menu too.
- Ask no longer shows the previous meeting's conversation after a fast switch between
  meetings.
- A model download that stops receiving data fails after a minute with a message, in
  place of waiting for ever. A server that does not send the file size no longer makes
  a good download fail.
- A failed save, for example on a full disk, no longer leaves a hidden `.margin-tmp`
  file beside the meeting.
- When Stop cannot queue a recording, the message names the folder that has the audio.
- Settings → Voices → Forget asks first, and says so when it fails.
- Tab stays inside the Reset dialog.
- The log no longer warns about the Screen Recording permission at each call Start.
  Margin records the call audio with System Audio Recording, which it checks itself.
- A meeting with no title gets one from its summary, in place of the first words of the
  transcript. The file keeps its name (D59).
- Settings in the notepad view: the traffic lights no longer cross the border of the icon
  list.
- A title typed during a recording, or a Settings change, no longer makes the wait after
  Stop longer. Margin transcribes the earlier pieces again during the meeting (D60).

## [0.0.9] - 2026-11-10

### Added

- Settings → General → Privacy → "Hide Margin from screen sharing". When it is on, people
  on a call do not see Margin when you share your screen, and screenshots leave Margin
  out. It is off by default (D54).

### Changed

- Settings → Recording → "Live transcript" can use Apple Speech in place of Whisper:
  Hindi and English, English (India) or English (US). Apple Speech runs on the Neural
  Engine, so the live transcript no longer drops lines while Margin transcribes an earlier
  meeting. Hindi and English writes the Hindi in Latin letters. It needs macOS 26.
  Whisper stays the default, and the final transcript does not change (D56).
- During a recording, the Margin window hides and a small recording chip shows the time at
  the right edge of the screen. Point at it for Stop and Notes. Stop needs two clicks.
  Click the chip to go back to your notes, and drag it up or down to move it. Settings →
  Recording → "Show the recording chip" turns it off (D53).
- With the recording chip on, a recording started from the menu bar, the global shortcut
  or a notification does not bring the window forward (D53).
- "Transcribe during the meeting" works with the Best model too. An 80-minute meeting with
  Best is ready about 3 minutes after Stop, not about an hour. On a MacBook Air M4 it uses
  about the same battery as Balanced (D52).
  [Corrected in 0.0.12: the 3 minutes were measured on a replay of one call, with a debug
  build. In nine real calls of 30 minutes or more, rolling transcription stopped itself in
  seven, and the wait after Stop was 13 to 104 minutes. See docs/open-risks.md.]
- With Best, the live transcript uses Balanced in place of Fast, which is more accurate.
  Margin downloads Balanced (488 MB) in the background after the update. Until it is
  there, the live transcript uses Fast, and recording does not wait for it (D52).
- Settings → Transcription says what to do for meetings that mix two languages, such as
  Hindi and English: keep Auto-detect and use the Best model.
- When the speech models are ready, Settings shows their size on this Mac without a full
  progress bar.

### Fixed

- Quit asks first while a meeting is still being transcribed, and names the meeting. Keep
  Running is the default. Before, a Quit could stop the transcription, and Margin started
  it again from the beginning (D55).
- A summary by Claude no longer shows the line "Agent input coverage: …" at its end. The
  meeting file keeps it. When part of the meeting did not reach the summarizer, the
  meeting shows a short note instead.
- Text that scrolls under the Ask bar fades out, so no words show between the bar and the
  bottom of the window.
- The red recording dot sits next to the timer.
- A finished transcript no longer fades in each time you open the meeting. Only new live
  lines do.
- A long folder path wraps as a whole and does not break in the middle of a word.

## [0.0.8] - 2026-11-09

### Changed

- Ask is a bar at the bottom of the window. Click it or press ⌘J, and it opens upward. An
  answer keeps going when you close it (D50).
- The window can be as narrow as 440 px, to sit beside a call or a browser. A narrow
  window shows the sidebar as a drawer, and a meeting shows Notes or Transcript, picked
  with a switch (D51).
- ⌘\ hides and shows the sidebar.

### Fixed

- In a window under 900 px wide, the home page text no longer gets squeezed into a narrow
  column.

### Development

- TypeScript 5.9 checks the UI.
- The e2e pass opens Ask from its bar, and checks a narrow window and the sidebar toggle.

## [0.0.7] - 2026-11-08

### Fixed

- Transcribe during the meeting gives the same transcript as transcription after Stop.
  Each piece now ends where core's chunker starts a new chunk. Before, about 12% of the
  words on a long call were different, and words at the cuts were lost (D49).

### Development

- Every change goes into the `next-release` branch, Dependabot's updates too. Merging
  `next-release` into `main` tags the version and drafts the release.
- `scripts/bump-version.sh` runs on Linux too, and dates the section of the version that
  is released.

## [0.0.6] - 2026-11-07

### Development

- Vite 8 and @vitejs/plugin-react 6 build the UI. Playwright 1.64 runs the e2e pass.
- A merge into `main` releases its version: the release workflow tags the merge commit,
  builds and notarizes the app, and drafts the release with the version's CHANGELOG
  section as its notes. Work for a release goes into a `release/X.Y.Z` branch.
- `scripts/bump-version.sh X.Y.Z` sets the version in every file that holds it.
- CI checks that the versions agree, and that a release pull request has a new version
  and release notes.
- Dependabot groups its updates, and opens no major update for React or TypeScript.
- The workflows use actions/checkout v7 and actions/cache v6.

## [0.0.5] - 2026-11-07

### Added

- A menu bar item, **Settings…**.
- A permission error has an **Open Permissions** button that opens Settings → Permissions.
- Settings → About shows the Margin version and the minutes-core version.
- `scripts/make-icons.swift` (`bun run icons`) draws every icon from one source.

### Changed

- Settings is a page in the main window, in place of a sheet. A list of sections is on the
  left: General, Recording, Transcription, Summaries, Voices, Permissions, Integrations,
  Updates, About and Start over. *Back* or Esc returns to the meeting, search and scroll
  position you left, and ⌘, opens the section you used last.
- ⌘⇧R and ⌘⇧I start a recording from Settings, and ⌘J and ⌘F work there too.
- A new app icon: a sound line in the margin crosses the rule and becomes handwriting. The
  menu bar icons match it, and the logo shows in setup, on Home and in the sidebar.
- minutes-core comes from upstream `silverstein/minutes` again. Upstream merged Margin's
  transcript checkpoint patch
  ([silverstein/minutes#1316](https://github.com/silverstein/minutes/pull/1316)), so
  Margin no longer uses the `askysh/minutes` fork. minutes-core is pinned by commit
  `209265f` until upstream tags a release that contains the patch (D48).
- `scripts/bump-upstream.sh` takes an upstream tag or commit.
- The repository docs: a new README, CONTRIBUTING.md, CODE_OF_CONDUCT.md, AGENTS.md,
  this changelog, issue and pull request templates, and a docs map in
  [docs/README.md](docs/README.md).

### Fixed

- A name or word list typed just before you leave Settings is saved.
- In the Reset dialog, Esc closes only the dialog, and focus returns to *Reset Margin…*.

## [0.0.4] - 2026-11-06

### Added

- Rolling transcription. With Fast or Balanced, Margin transcribes the meeting in pieces
  of about 2 minutes while it records. After Stop, only the last piece or two is left.
  On a 60-minute test call, the transcript was ready 6.5 s after Stop, against 236 s
  before (D47).
  [Corrected in 0.0.12: this was one test call, played at 3 times real time. Rolling
  transcription can fall behind in a real call and stop for that meeting. Then the rest is
  transcribed after Stop. See docs/open-risks.md.]
- Settings → Recording → "Transcribe during the meeting", on by default. With Best it is
  off.

### Changed

- minutes-core comes from the `askysh/minutes` fork: v0.32.1 plus one patch for transcript
  checkpoints, pinned by commit. The same patch went upstream as a pull request (D46).

## [0.0.3] - 2026-11-06

### Changed

- After Stop, the processing view shows the live transcript at once, as a draft (D44).
- The meeting opens as soon as minutes-core writes its file, before speakers are
  separated. It fills in when the job completes (D42).
- Notes stay editable the whole time. During processing they go into the job's notes
  draft (D43).
- The Homebrew tap workflow closes the open tap pull requests of older Margin versions.

## [0.0.2] - 2026-11-06

### Changed

- A meeting opens before its summary. Margin writes the summary after the meeting is
  ready and shows that it is writing it. Claude gets 15 minutes for a summary, up from 5
  (D40).
- The live transcript uses the chosen model, so it is no longer empty when the `base`
  model is not downloaded (D41).

### Fixed

- The Homebrew tap workflow trusts the tap before it loads the cask.
- Quitting no longer warns about an update when nothing is downloaded.

## [0.0.1] - 2026-11-06

The first release.

### Added

- A notepad-first meeting app on minutes-core v0.32.1: record a call (microphone and
  system audio) or an in-person meeting, with a live transcript beside your notes and
  You / Them labels in calls.
- Processing in a background worker: transcription, speaker separation, an optional
  summary, and a Markdown file in the folder you choose.
- Setup in five steps, each with a default.
- The meeting view: editable notes and title, speaker rename with voice recognition,
  action items, Copy as Markdown, Summarize again, and playback from any transcript time.
- The library, grouped by date, with search over titles, notes and transcripts, and a
  people filter.
- Ask: questions about one meeting or all of them, through your own `claude` CLI, with
  read-only access to the meetings folder.
- Settings: microphone, stop after silence, call suggestions, open at login, meeting
  language, speaker separation, names to spell right, summary language and instructions,
  and how long to keep audio.
- Reset, which keeps meetings, models and voices by default.
- The menu bar with the recording time and recent meetings, notifications, sound cues,
  and an optional global shortcut, ⌃⌥⌘R.
- A release signed with a Developer ID and notarized by Apple, a DMG, a Homebrew cask
  (`brew install --cask askysh/tap/margin`) and in-app updates (D38, D39).
- A security policy.

[0.0.5]: https://github.com/askysh/margin/compare/v0.0.4...HEAD
[0.0.4]: https://github.com/askysh/margin/compare/v0.0.3...v0.0.4
[0.0.3]: https://github.com/askysh/margin/compare/v0.0.2...v0.0.3
[0.0.2]: https://github.com/askysh/margin/compare/v0.0.1...v0.0.2
[0.0.1]: https://github.com/askysh/margin/releases/tag/v0.0.1
