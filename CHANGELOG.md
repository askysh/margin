# Changelog

All notable changes to Margin are in this file. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). Decision numbers (D1, D2 and so
on) point to [DECISIONS.md](DECISIONS.md).

## [0.0.16] - Unreleased

### Added

- *Summaries finish by themselves.* A new meeting whose summary failed gets one in the
  background: Margin tries again 10 minutes later and an hour after that, one meeting at a
  time, only while it is not recording or transcribing. A recording that starts stops the
  try. While Claude is signed out, Margin waits and uses up no try. It leaves old meetings
  with no summary alone, and a meeting that has a section you wrote yourself, such as
  Decisions (D218).
- *Search by meaning* in Settings → Knowledge: search also finds meetings that say the same
  thing in other words, ranked together with word matches. Off by default. The model
  (about 310 MB) downloads only when you click Download. It needs a helper that release
  builds do not have yet (D215, D216).
- Settings → Knowledge → Review: facts that Margin is not sure of wait for Accept, Edit or
  Reject before they go into the wiki, and names that may be one person can be merged on a
  click (D214).
- *Keep audio on this Mac* in Settings → General: when a meeting is ready, its audio moves
  out of the meetings folder, so Google Drive or iCloud gets only the transcript and
  notes. The meeting still plays it, and *Keep audio* still applies: old audio in this
  folder goes to the Trash. The audio stays when you uninstall Margin. Off by default (D213).
- A conflict copy from your sync app (`Plan (1).md` beside `Plan.md`) is marked in the
  library. The meeting compares both versions and keeps the one you pick. The other goes
  to the Trash (D212). Two meetings with one name and different dates or lengths are not
  marked (D227).
- A meeting that another app changes (Obsidian, Google Drive, iCloud) shows the change at
  once. With unsaved notes, Margin asks "Changed on disk. Reload?" and keeps your notes in a
  draft until you answer (D211).
- Settings → Summaries shows whether the Ollama model is downloaded, ready or loaded, and
  downloads it on a click. It shows the size of the download for the models that Margin
  names: llama3.2, gemma3 and qwen3 (D230). Margin asks Ollama
  to keep the model in memory for 10 minutes after each use. When a recording starts, the model leaves the memory (D210, D225).
- *Answer without thinking first* in Settings → Summaries, for Ollama. Models such as
  qwen3 now answer at once, so a summary takes less time. On by default (D69).
- *Speaker model* in Settings → Transcription: *Better* tells similar voices apart. In a
  test with four people it found all four and gave a third as many wrong speaker labels,
  and it takes about 7 minutes per hour of meeting instead of 2. Choosing it downloads its
  32 MB set at once. After a change, name each person again, because saved voices do not match
  the other model. On a slow computer, a long meeting can pass the 15-minute limit of core and
  get no speaker names (D72).
- Settings → Knowledge: keep core's knowledge wiki after each meeting, with the meeting's
  people and, when Margin writes a summary, its decisions and action items. No model
  writes the wiki. A meeting whose summary fails still goes in, without the summary's
  decisions and action items. Also a command to run after each meeting, with *Use Margin
  Desk*, which quotes the paths of Node and Margin Desk (D70). It runs once, when your notes,
  the clean-up and the summary are in the file (D224). While you have folders or hidden
  meetings, the wiki and the command do not run, and Settings says so.
- The last setup step says that Margin Desk is in Settings → Knowledge (D74).
- A Hindi + English model for Hindi-heavy calls, from a file you add: `ggml-hinglish.bin`
  in the models folder. Margin refuses it until the file is there and complete. While it is
  selected, meetings are transcribed as Hindi, and transcribing during the meeting is off.
  When the file goes missing or breaks, core uses another installed model with your earlier
  language, and Margin says so at Start and when the meeting is ready (D81, D83).
- Settings → Transcription and setup add the Hindi + English model with a file chooser.
  Margin checks the file, copies it into the models folder, and shows whether it is added,
  ready or not a whole model (D204).
- Hold and Resume on the recording chip, in the live view and in the menu bar. Nothing is
  recorded while on hold, and the note lists each hold under *Held* with its clock times
  (D205). Margin reminds you every 10 minutes that the recording is on hold (D228).
- Mute your microphone during a call, from the chip, the live view or the menu bar. The
  call audio is still recorded, and the silent-microphone warning stays quiet while you
  are muted (D206). Margin shows the real state: when another app ends the mute, the button
  changes and Margin tells you (D228).
- Mac only: Snap the shared screen from the chip or the live view. The image and its text show
  in the meeting under *Screens*. They stay in Margin's own folder on this Mac. They are not in
  the meeting file, so a synced folder, Ask, the MCP server, search and *Copy* do not get them
  (D207, D222).
- Mac only: *Snap the shared screen when it changes* in Settings → Recording does it by itself,
  at most every 20 seconds. Off by default. If a test build saved it as on, it stays on. It
  works for a Zoom call and for Google Meet installed as an app. For all other calls it takes
  nothing, and Snap still works (D222).
- Margin asks for Screen Recording only when you click Snap or turn on that switch. The start
  of a recording never asks (D222).

### Changed

- The live view's warning about a silent microphone offers *Change microphone*, which opens
  Settings → Recording. During a recording, Settings opens on Recording, and the toolbar
  says *Recording* beside the timer while Settings is open (D68).
- Setup and Settings say that ⌘⇧R works in Margin, and that a shortcut in Settings starts
  a recording from any app (D74).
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

- Quit during the first summary of a new meeting no longer loses it, also when the meeting is
  short: Margin writes the summary at the next start, and the command after each meeting waits for
  it (D229).
- Delete during a summary no longer waits for the model. Margin stops the summary, and the notes
  that you typed go to the Trash with the meeting (D229).
- The first folder and the first *Hide* wait for one command after a meeting, not for all of them,
  and Margin says what it waits for. A change to the knowledge wiki cannot end after the first
  folder is there (D229).
- A crash while commands after meetings run loses at most the one that runs. The others start later
  (D229).
- When a meeting gets another name in its new folder, the links to its old screen pictures follow
  (D229).
- Delete also takes audio that is on its way to this computer, and pictures of the screen that are
  not with their meeting yet (D229).
- The pictures of a recording stay when Margin could not process it or stopped in the middle. When
  you make a meeting from its audio on the start page, the meeting gets them. The pictures of a
  recording that is too short to save are deleted (D229).
- A recording that failed is no longer deleted as too short when one side of the call has sound
  (D229).
- One file that cannot be read in the meetings folder no longer keeps the audio of another meeting
  away from it (D229).
- A call whose mixed audio stopped early offers the side that has the sound, also when the mix has
  some seconds (D230).
- A Reset that deletes your meetings also moves the pictures and the typed notes that an earlier
  Reset kept to the Trash (D230).
- One meeting that Margin cannot finish no longer stops the meetings after it (D230).
- *Reset* that keeps your meetings also keeps the pictures of a recording that made no meeting.
- Stopping a summary also stops Claude where `pgrep` does not work.
- *Keep* on a conflict copy keeps the link to the audio and the pictures on this computer (D229).
- Notes that wait in a draft stay when the meetings folder is not there at the start, for example on
  a disk that is not connected (D229).
- After a quit while audio moves to this computer, a meeting that you moved to another folder keeps
  its audio (D229).
- The wiki no longer loses the facts of a meeting that you edited, when you merge two people or a
  new meeting comes in (D229).
- After a reload of the page, "Changed on disk. Reload?" asks again at once (D229).
- The help of *Snap the shared screen when it changes* shows the name of the app.
- Windows only: audio that a test build of 0.0.16 kept in `%LOCALAPPDATA%\Margin\audio` plays again
  (D229).
- A meeting that has a folder of screen pictures beside its file can move to another folder. All
  its files move, or none (D222).
- Delete also takes a meeting out of the list of summaries to try again, and takes its facts out
  of Settings → Knowledge → Review (D222).
- Settings → Knowledge → Review and *Merge* do nothing while you use folders. Before, a merge
  could put meetings of different folders, and hidden ones, on one page of the wiki (D222).
- Another program on this computer, or a web page, can no longer reach Ollama through the port
  that Margin opens for a summary (D222), and it cannot stop a summary there (D229).
- Notes that another app changed are no longer replaced without a question. If you leave the
  meeting before you answer, the file keeps both texts (D211).
- The first change to your notes after a start no longer counts as a change of another app
  (D211).
- Moving a meeting no longer brings the audio that you keep on this Mac back into the
  meetings folder, and a quit while audio moves there no longer separates it from its
  meeting (D213).
- A meeting with `keep_audio: true` keeps its audio when *Keep audio* deletes old files (D213).
- `brew uninstall --zap` leaves the audio that you keep on this Mac (D213).
- The number of speakers in a meeting has no limit. In a test build, 10 or the number of
  invited people was the limit, and it could put two people on one label (D223).
- A question in Ask about a meeting from a test build no longer sends the text of its *Screens*
  section to Claude with the question. Claude can still read that section when it opens the
  file (D222).
- Fixed: the log no longer fills with the "calendar access not granted" warning; it says so
  once an hour (core patch #67).
- A long meeting's summary with Ollama no longer fails when one part takes longer than 2
  minutes: each part may take 10 minutes. A lost connection or a server error is asked again
  once (D218, D225).
- Summaries made with Ollama no longer lose part of a long meeting: Margin asks Ollama for
  a window that fits each part, 8192 tokens or more, instead of its default 4096, which cut
  each part of the transcript short without saying so. A larger `num_ctx` in your Modelfile
  stays (D217, D225).
- A recording that starts right after a summary is written no longer removes Margin's own marks
  from the meeting file, such as the link to its *Screens* (D222).
- Search excerpts no longer show `**`, `__` and backticks.
- The ruling of the notes now sits under each line of text, also under the placeholder.
- Lines that Whisper makes up on silence or noise are removed from a new meeting's
  transcript before its summary: "Thanks for watching", "Продолжение следует...", subtitle
  credits, and its own prompt read back ("Preserve spelling exactly when heard"). Each
  removed line is kept in a hidden `.<meeting>.scrubbed.txt` beside the meeting, and Delete
  takes that file too. The meeting shows how many lines went, with *Show* and *Put back* for
  each line. A silence phrase goes only when it is the whole line, so "Thank you for
  listening, any questions?" stays. "Thank you for listening." stays after real talk, and the
  first words of a meeting with no title stay (D71, D90, D226).
- That clean-up keeps more real speech: a call of only "Yes.", "No." and "Okay.", one short line in
  another script such as Russian or Arabic, "(laughs)", a title that is said twice, and talk about
  subtitles (D230).
- When Ollama is too slow for a summary, the message now says so and names the time limit. For
  another failure, such as a model that does not start, it shows the error of Ollama. Before, the
  reason was only "provider_error" (D230).
- Settings shows no guess for the download size of a model that Margin does not know (D230).
- A recording with nothing real left is marked *no speech*, and an untitled one is named
  "No speech recorded", instead of getting an invented title and summary (D91).
- A meeting that finished while Margin was closed is cleaned and summarized at the next
  launch. Meetings that were already done are never rewritten (D90).
- Meeting titles no longer end with "...": a title that core cut is cut at a word. A
  meeting named from the first words spoken is renamed by its first summary, unless it came
  from your calendar. *Summarize* and *Summarize again* never rename a meeting (D92).
- The summary prompt now asks the model not to open with "Here is a summary" or close with
  an offer (D94).

## [0.0.15] - 2026-12-26

### Added

- Each folder has a home page. Click the folder in the sidebar to see its meetings of today, or
  its last ones, and its next calendar events. *Not sorted* and *Hidden* have one too. A click on a
  folder now leaves the open meeting (D140).
- The Margin logo in the sidebar opens the home page of all meetings. So does ⌘⇧H, or Ctrl+Shift+H
  on Windows.
- *Show on the home page* in the settings of a folder. Turn it off to keep the meetings and the
  calendar events of that folder off the home page of all meetings (D140).
- Windows only: Margin Notes warns you one minute before *Stop after silence* ends a recording. Say
  something to keep it going. A Mac already has this warning (D142).

### Fixed

- On a Mac, *Restart to update* keeps the icon that you pinned to the Dock. Before, a second icon
  came beside it. The update to 0.0.15 itself can still do it one last time (D139).
- *Restart to update* does not cut off a recording that starts in the same moment.
- A damaged m4a file can no longer make Margin ask for gigabytes of memory.
- *Stop after silence* works also when your headset or the sound of the call is gone. Before, a
  recording that you forgot could run on for up to 8 hours. A recording in the room now also ends
  when its only microphone is away for longer than the limit (D141).
- When your microphone fails, Margin does not pick a virtual cable to replace it.
- Windows only: the two sides of a call stay in step when a Bluetooth headset wakes up late, after
  a short gap, and after the PC slept. Much less of the first words after a gap is cut.
- Windows only: when you change the speakers during a call, a device that opens slowly is recorded
  again. Before, the other side could be silent for the rest of the call.
- Windows only: the last words before *Stop* are kept when the microphone hangs for a moment.
- Windows only: the time that the PC sleeps does not count for *Stop after silence*.

## [0.0.14] - 2026-12-25

### Fixed

- Margin no longer says "Your side is missing" when you were only silent. Some microphones,
  and voice isolation, send no sound at all while you do not speak, and 0.0.13 took that for a
  lost recording: during a call and on older meetings. Now it says so only when the microphone
  really stopped. Wrong lines on older meetings go away by themselves (D138).
- A meeting opens at once. 0.0.13 read all the audio of an older call first, and the page
  stayed empty. With audio that is only in iCloud or OneDrive, that took very long (D138).
- A recording that is only in iCloud or OneDrive plays when it is downloaded. Before, Margin
  gave up after 10 seconds. The page now says what it waits for, and has *Try again*.
- A call in which one side was silent says "No sound came from your microphone", not that your
  microphone was not recorded (D138).
- The start page no longer says "Your first meeting starts here." while your meetings are being
  read. It says "Reading your meetings…" (D138).

## [0.0.13] - 2026-12-25

**Before you go back to 0.0.12:** an older version does not know folders, *Hidden* or restricted
meetings. The limits for Claude do not exist there. Ask and summaries can send every meeting,
also a hidden one, to the one Claude account that the older version uses. Do not use Ask or
summaries there, and turn automatic summaries off before you record. Your meeting files stay as
they are.

### Added

- A speech model for meetings that mix Hindi and English, in setup and in Settings →
  Transcription. It is TheWhisper by TheStage AI. Many English words come out in Hindi letters
  (D137).
- Margin Notes for Windows records a call: your microphone and the other people, with no
  extra driver. *Record call* is in the window, in the notification area, on Ctrl+Shift+R
  and on the shortcut for every app, which now starts a call. Ctrl+Shift+I records a meeting
  in the room. The recording has all the sound that the PC plays. Margin warns when it hears
  nothing from the other side while you speak, and when the PC plays no sound at all for two
  minutes (D104).
- Margin suggests to record when a call starts, now on Windows too, and for a call in a browser.
  It looks at which programs use the microphone, so Zoom or Teams that is only open does not
  count. For a browser it says *Your browser is using the microphone*. It asks one time for each
  call, and not when your calendar already offers the meeting (D119, D130).
- Margin Notes for Windows has the recording chip. When a recording starts, the window now
  hides and a small chip shows the time at the right edge of the screen, with *Stop* and
  *Notes*. It never takes the keyboard from the call. Settings → Recording → *Show the
  recording chip* turns it off, and then the window stays, as before (D119).
- Margin Notes for Windows has *Open Margin when you sign in* (Settings → General). It
  starts in the notification area, with no window. It is off until you turn it on. When you
  turn it off in Task Manager or in Windows Settings, the switch says where to turn it on
  again (D119).
- Folders. Put meetings in folders with a name and a colour: drag them, right-click them,
  or click the folder on the meeting. Pick several with Shift or ⌘ (Ctrl on Windows). Each
  folder is a real folder on disk, so Obsidian shows it too. Every move has *Undo* (D107).
- Each folder has its own Claude account, or none. Only that account writes its summaries
  and answers in Ask. A new folder starts with *No Claude*, and meetings in no folder have
  none. Nothing changes until you make your first folder (D107).
- *Hide* takes a meeting out of the list, the search and the menu bar.
- A folder can take meetings by who is invited, such as `@example.com`. With new rules, Margin
  offers to sort the meetings that you already have.
- Calendars, on macOS and Windows. Settings → Calendar takes private calendar links from
  Google, Outlook and others, and on a Mac the calendars of the Mac. You can add several of
  each. When a meeting starts, Margin names it and offers *Record call*, with the title filled
  in. It never records by itself (D118).
- A meeting goes into a folder by itself only when you start it from Margin's message. When you
  start a recording yourself, Margin asks "Is this Weekly review?" in the window. One click gives
  the title, the people and the folder. With no click, the meeting stays in *Not sorted* and
  takes nothing from your calendar (D107, D118).
- A calendar can choose the folder of its meetings. When there is a doubt, the meeting stays in
  *Not sorted* (D118).
- The same meeting in two calendars shows once. Two meetings at the same time are both offered
  (D118).
- A calendar link is only in the Keychain or the Credential Manager.
  *Remove* and *Reset Margin…* delete it on this computer (D118).
- Setup has a calendar step that you can skip.
- *Add a recording*: drop audio files on the window, or choose them from Home, from the menu
  of the Record button or from the menu bar. Margin takes m4a, mp3, wav, aac, Ogg and Opus
  files (`.opus`, `.ogg`, `.oga`), such as the voice notes of messaging apps. It needs no
  other program. It copies the file and never changes the original. The meeting has the date
  of the recording, and the file name as its title when a person wrote that name. The same
  recording again opens the first one. When a file is damaged or not complete, Margin adds
  what it can read and says how much is missing (D108).
- An added recording under 3 minutes becomes a Note: the title, the words and the action
  items, with no speakers. *More* → *Turn into a meeting* makes a meeting with speakers from
  it, as a new file in the same folder. The Note stays as it is (D108).
- *Phone recordings*, in Settings, off by default. Choose a folder in iCloud Drive, Google
  Drive, OneDrive or Dropbox. While Margin runs, it adds each new recording in that folder
  once. The file stays in the folder. Settings has the steps for iPhone and Android, and
  names each file that Margin did not add (D108).
- *Keep audio* counts the days of an added recording from the day that you added it. It
  deletes only a file that Margin's own records name, so the audio of a meeting that you
  renamed or moved in another app stays (D108).
- *Connect Claude* in the settings of a folder. Claude Code or Claude Desktop can then list,
  search and read the meetings of that folder, and nothing else. It cannot change them. What
  Claude reads leaves your computer. claude.ai on the web and on the phone cannot connect
  (D113).
- A meeting with `sensitivity: restricted` in its properties never goes to Claude: not for a
  summary, not in Ask and not through *Connect Claude*. Ollama on this computer can still
  write its summary (D113).
- Margin names an old `minutes` entry in a Claude config, which reads every meeting, and
  offers to remove it.
- Before you go back to a Margin version from before this one, choose *Disconnect* for each
  connected Claude app. An older Margin does not know the connection. When Claude starts it,
  the app opens, and Claude gets no meetings (D113).
- Settings → Summaries shows the email of each Claude account on this computer.
- Margin says when your side is not recorded, within seconds: in the window, in the
  recording chip and in one notification. It says since when, and from when it works again.
  On Windows it says the same when it loses the sound of the call (D117).
- A finished meeting says which parts were not recorded, at the top and in the transcript,
  for example "Your side is missing from 0:41 to 2:16." It says this only for a recording that
  Margin made (D117).
- During a call, a small meter for your side and one for the other side show which of the
  two has sound (D117).
- The start page shows what you need today: the meetings of today with their state, and,
  when *Start notes from my calendar* is on, your next events with *Record call* beside
  the next one (D123).
- Search understands days: "yesterday", "monday", "last week", "dec 15", "15/12" or
  "december", alone or with words, such as "pricing last week". A line above the results
  says which days it used (D120).
- A click on a search result opens the meeting at the line that matched, and marks it for a
  moment (D121).
- The player has a speed of 1×, 1.25×, 1.5× or 2×, and buttons to go back and forward 10
  seconds. Space plays and pauses, and the arrow keys go 10 seconds (D127).
- *Text size* in Settings → General, from 90% to 150%. ⌘ or Ctrl with plus, minus and 0 do
  the same (D126).
- Select a wrong word in a transcript and choose *Add to names and words* to add the right
  spelling. It helps your next meetings (D128).
- *Show file labels*, above the transcript, shows the labels that Margin joined into one
  person, and lets you name one label alone (D106).
- Each speaker has a quiet colour, in the chips and in the transcript. You stay green, and
  lines of no certain person stay grey. A name does not move the colours of the others
  (D112).
- When you name a speaker, the people of the meeting who have no voice yet are there to
  click. A click fills the name box, and *Rename everywhere* confirms (D112).
- While Margin records, a small red dot shows in the menu bar, before the elapsed time. The
  icon itself does not change.
- *Settings → About → Third-party notices* opens the licenses of the other software in
  Margin and of the speech models (D115).

### Changed

- Setup and Settings now say which speech model to take for English, and which one for Hindi and
  English together (D137).
- Each person in a call has one name. Your side was often split between "You" and
  "Speaker 1", and the other side between "Them" and "Speaker 2". Margin now joins these
  labels when it is safe, also in older meetings, and the files stay as they are. A rename
  names every line of the person (D106).
- "You", "Them" and "Unknown speaker" no longer take a speaker number, so the numbers have
  no holes. Lines that Margin cannot give to one person come last (D106).
- Search finds a meeting when it has all your words, in any order: in the title, the people
  or the text. Before, the words had to stand side by side, and people were not searched.
- A search looks in the folder that the list shows. One click searches everywhere. A hidden
  meeting is found only when *Hidden* is chosen (D120).
- Search says which folder a meeting is in.
- *Copy* gives formatted text, so a summary pastes well into mail, chat and documents. An
  editor that takes only text gets Markdown (D125).
- The top of a meeting is shorter. The date, the times, the length and *Details* are one
  line, and wrap only when the window is narrow (D109).
- The people of a meeting show as names, also when the calendar gives only an email address.
  The address is in the tooltip. You show as *You*, and a long list ends in "+7 more" (D109).
- When a meeting was ready shows there only for a few minutes, or when it took more than 10
  minutes after *Stop*. Later it is in *Details* (D112).
- The list of meetings shows the day of each meeting, for example "Tue · 3:39 PM" or
  "22 Dec · 11:45 AM". Before, it showed only the time under "This week" and the months.
- After *Stop*, Margin finishes the piece that it transcribes at that moment, which takes a
  few seconds, and says *Finishing the last minutes*. Before, *Stop* could wait 20 seconds
  (D114).
- When you record a new meeting while the last one is transcribed, the live view says so.
  Margin transcribes the new meeting after that. The recording itself does not wait (D114).
- *Start notes from my calendar* moved from Settings → Recording to Settings → Calendar. When it
  was on, the calendars of your Mac stay on (D118).
- Margin sees a call link that is only in the notes of an event, such as a Google Meet link. It
  offers no meeting that you declined (D118).
- With folders, Ask is about a meeting or a folder, not about all meetings.
- With folders, Ollama gets a meeting that is in no folder, hidden, or in a folder with *No
  Claude* only when it runs on this computer with a model that is not a cloud model (D107).
- With folders, Margin needs Claude Code 2.1.248 or later (D107).
- Settings → Integrations no longer shows an MCP snippet. It points to *Connect Claude* in
  the settings of a folder (D113).
- Only one Margin runs at a time. A second start shows the window of the first.
- A long title that was cut in the middle of a word now ends at a whole word, with "…". The
  file keeps its name (D124).
- A new logo, simpler than the old one. The green line is the margin. The stroke is a sound
  that becomes an M. It is in the app icon, the menu bar, the Windows tray, setup, Home,
  the sidebar, the recording chip and Settings → About (D103).
- *Copy*, *Summarize again*, *Hide transcript* and *More* are quiet buttons. They no longer
  look like the links above them (D112).
- Names of people are underlined only under the pointer or the keyboard focus (D112).
- The speaker chips have a thin edge in their colour, not dashes. Your chip has no edge
  (D112).
- Short notes have about three ruled lines under them, not eight. The page adds lines as you
  type. A click below them puts the cursor at the end of your notes (D112).
- The smallest text is a little larger (D126).
- A meeting of an hour or more shows "1h 12m", not "72m 4s".
- The calendar banner shows the time in the same style as the other times. Only one banner
  shows at a time. In a narrow window the banner has its own row.
- Setup and Settings say where each shortcut works: ⌘⇧R inside Margin, ⌃⌥⌘R from any app.
- A message in Settings shows at the top, so it does not cover the setting that caused it.
- In a narrow window, Settings keeps the names of its sections while there is room, and a
  click on a person opens the list of meetings.

### Fixed

- Windows: Margin transcribes during the meeting. Before, it could not read the audio while
  it recorded, so all of the work was left until after Stop. The same fault turned off the
  warning for a dead microphone (D104).
- A headset or AirPods that go away no longer end or empty a recording, on both systems. Margin
  records another microphone when there is one, and goes back when the headset works again. The
  part with no sound is silence, so the times stay right (D104).
- Margin needs much less work from the processor during a recording. It started a small program
  10 to 20 times per second to look for a call (D104).
- On the Mac, a call that starts quietly keeps both sides in step. Before, the other side could
  come too early in the transcript (D104).
- On Windows, Margin no longer transcribes many times slower while another program is busy, for
  example a browser or a call (D116).
- On Windows, notifications, short messages and errors say *Margin Notes*, the name of the app
  there. Before, most of them said *Margin* (D61).
- The Windows uninstaller deletes your calendar links from the Credential Manager. An update keeps
  them. The Microsoft Store version cannot do this, so do a Reset first there (D135).
- On Windows, a Margin that is ended while it starts Claude leaves no hidden process behind. Such a
  process could block the next update until you restarted the PC (D136).
- The window of the Windows app says *Margin Notes* everywhere, also in setup, in Settings and on
  the recording chip.
- Settings: when you change two switches in quick succession, such as *Sounds* and *Keyboard
  shortcut in every app*, both changes stay. Before, one switch could go back.
- A sentence no longer stands twice in the transcript, a few seconds apart (D104).
- Margin looks again at speech that the model jumped over. Before, up to half a minute of a call
  could be missing from the transcript, with no sign of it (D104).
- Without headphones, the words of the other person no longer stand under your name as often.
  Margin compares the sound, so a sentence that you repeat stays yours (D104).
- The live transcript no longer fills with one word that repeats (D104).
- A meeting no longer gets a name such as "Phone Ringing" from a sound at its start (D104).
- A call in Hindi and English keeps its Hindi lines. Before, Margin removed them when most
  lines were in English, and showed no sign of it (D104).
- On the Mac, *Stop after silence* ended a call that was still going, when both sides were
  quiet for that long. While a call program or a browser uses the microphone, a call
  recording now goes on, on both systems. After an hour with no sound at all, the limit counts again (D119).
- With the model Fast, a meeting with a title no longer loses words. Fast could write the title
  in place of what people said (D105).
- With *Start notes from my calendar* on, a meeting with several people is ready soon after
  *Stop* again. Margin threw away the text that it made during the meeting when the calendar
  listed the people in another order, and transcribed the whole call a second time. In 14 of
  26 measured meetings it did that, with a median of 31 minutes of work against 4. The
  meeting now takes its title and people from the calendar as it was about 2 minutes after
  *Start* (D105).
- Margin keeps one copy of the speech model in memory. With *Best*, a click on *Stop* or a
  new recording during a transcription could load the model twice, about 2 GB more (D114).
- A new meeting no longer writes over the sound file of a meeting with the same name whose
  note you deleted in another app. The old file gets the name "… (kept 1)" (D108).
- Your text in a meeting that failed is not lost on *Retry*. Margin keeps a hidden copy of the
  file beside it (D108).
- Notes that you typed in Margin while a meeting was not ready are not lost when you also
  changed its notes in another app. Margin adds your lines at the end of them.
- A meeting that you move to the Trash no longer leaves its title, its people or its text in
  Margin's own folder: not in core's job records, drafts, Ask, the logs or the speaker
  corrections. A recording that failed to process keeps its record, so that you can try it
  again (D122).
- When summaries were off, or written by Ollama, Margin could still send the start of a
  transcript to Claude, to find the names of the speakers. This happened for a meeting with
  a calendar event when Claude Code was installed. It does not happen any more (D107).
- A meeting in one room that you record with *Record call* no longer shows everyone as "You"
  (D106).
- A name that is only a guess stays on the voice that it was guessed for. Lines that Margin
  matched to no voice keep "You" or "Them" until you give the name yourself (D106).
- Windows: a meeting no longer goes missing from the list. When Margin read the list at the
  moment that a meeting file was being written, it left the meeting out until the next start
  (D104).
- Windows: a link to a meeting inside an Ask answer opens that meeting.
- The meeting list and the search results no longer show `[MICROPHONE]` or `[SYSTEM]` before
  the text of a line.
- A long title was cut in the middle of a word. It now takes two lines and then ends in "…".
  The full title is in the tooltip and shows while you edit it. This is also true during a
  recording.
- The attendees of a calendar meeting ran together and went under the transcript.
- The player showed "0:00 / 0:00" until the audio gave its length. It now shows the length
  from the meeting file.
- A text box in Settings keeps a text that Margin refuses, and says why below it (D111).
- A meeting that failed said that it opens when its transcript is ready.
- The list of meetings says so when it is empty.
- `margin --version` and `margin --help` print and end. Before, they started a second copy of
  Margin on your data.
- Setup did not fit a narrow window, and its rows and bars had different widths.
- Long lines in *Details* were cut at the right.
- Small green labels and grey text in the light theme were too pale to read well.
- A meeting opens at once, also after some thousand recordings. Margin read the records of all
  recordings each time (D131).
- Moving many meetings to a folder, *Sort them now* and *Undo* are fast. With 5,000 recordings,
  100 meetings took a minute, and take 2 seconds now. A move that is longer than a second says
  how far it is (D131).
- *Move to Trash* does not hold up other moves while Margin adds a long recording.
- When more than 30 meetings became ready together, the older ones stayed without your exact
  notes, their title, their folder and their summary (D132).
- A meeting that became ready while Margin was closed gets its summary and its message at the
  next start (D132).
- You can hide a meeting at once, also while Margin writes its summary or works on another
  meeting. No Claude account gets any part of it after the click. Before, the first *Hide* and the
  first folder were refused until all work was done (D133).
- When the disk is full at *Stop*, the message names the place where the audio really is. The
  start page shows each recording that has no meeting, with *Make a meeting* (D134).
- When your meetings folder is not there, such as on a disk that is not connected, the start
  page says so, with *Choose the folder…*. Margin made a new, empty folder before. It now does
  that only for a recording, and says where the recording went (D134).
- After a change of the meetings folder, Margin asks you to choose the Claude account of each
  folder again. They were off before, with no message (D134).
- A job that failed because of a missing speech model says what to click in Margin (D134).
- *Reset Margin…* with *Keep my meetings* keeps the title, the notes and the live transcript of
  a recording that is no meeting yet, beside its audio in `failed-captures`. The dialog says that
  your folders lose their Claude accounts and rules (D134).
- The question *Is this Weekly review?* always shows after a start by hand. Sometimes the window
  lost it in the first moment of the recording (D118).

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
