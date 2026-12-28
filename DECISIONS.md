# Decisions

Product and technical decisions made without asking. Each one lists the options and the pick.

## D1. Product name: "Margin"
- Options: reuse "Minutes" (it confuses the two apps, and both are installed side by side),
  "Margin", "Notch", "Scribe".
- Pick: **Margin**, for notes in the margin of a meeting. Bundle ID
  `com.akashmishra.margin`, following benchbar's `com.akashmishra.benchbar`. It is easy to
  rename before the first release.

## D2. Shell: Tauri v2 + React + TypeScript (Vite)
- See docs/research.md §2.

## D3. Isolate our state from the upstream Minutes.app
- Context: upstream Minutes.app is installed and running on this Mac. It owns `~/.minutes`
  and `~/.config/minutes`.
- Options:
  - (a) Share them. Both apps then fight over `recording.pid`, a `minutes stop` from either
    one stops both, and our Reset would wipe its config.
  - (b) Isolate with `MINUTES_CONFIG_PATH` and `MINUTES_DATA_DIR`.
- Pick: **(b)**. Config is `~/Library/Application Support/Margin/config.toml`, and state
  goes in `~/Library/Application Support/Margin/state/`.
- Exception: `voices.db` is hardcoded to `~/.minutes`, so it is shared.
  See UPSTREAM-PATCHES.md #1.
- Cost: MCP and the `minutes` CLI do not see our state by default. Settings shows the
  `MEETINGS_DIR` snippet that makes MCP read our meetings.

## D4. Output folder is written to directly (no vault symlink/copy)
- Default `~/Documents/Meetings`. The user can pick any folder, such as a subfolder of an
  Obsidian vault or of iCloud Drive.
- We leave `[vault]` disabled. That removes upstream's symlink/copy setup, which is the
  file-management pain point.

## D5. System audio via Core Audio process tap (not ScreenCaptureKit)
- The core tap needs macOS **14.4+** and the "System Audio Recording" permission, not
  Screen Recording.
- The brief says to request screen recording, but the tap does not need it. We ask only
  for what we use, and say why.

## D6. Summaries default to None
- We always write `summarization.engine` explicitly, because a missing key means `auto`,
  which silently runs `claude -p`.
- The choices are None, Claude CLI (`agent` engine with the claude command) and Ollama.

## D7. Speaker rename rewrites the Markdown
- Upstream stores renames only as overlay rows bound to the file's hash, which any later
  edit invalidates.
- We rewrite the transcript labels and `speaker_map` in the file so Obsidian shows names.
  Then we write the overlay row against the new bytes, and save a voice sample so the
  person is recognised next time.

## D8. Live "You / Them" labels are a host-side heuristic
- Upstream live lines have no speaker.
- In call mode we compare the RMS of the `.voice.wav` and `.system.wav` windows for each
  line. The UI shows these labels as approximate. Proper diarized labels replace them
  after processing.

## D9. Calendar lookup is off in v1
- **Changed by D67:** the calendar comes back as a switch, off by default, with its own
  permission step in the foreground.
- minutes-core matches a recording to the calendar event at the same time, through an
  EventKit helper. It runs inside the background processing worker, so it would raise a
  Calendars permission prompt in the middle of processing, with no explanation in the UI.
- Pick: `calendar.enabled = false` in new configs. Info.plist still carries
  `NSCalendarsFullAccessUsageDescription`, so a later opt-in (a Settings toggle with its
  own permission step) only needs UI.
- Call-app detection (a "Zoom looks active" banner) ships, since it needs no permission.

## D10. Delete means "move to the Trash"
- Deleting a meeting and resetting with "delete meetings" both move files to the Trash.
  Reset moves only files Margin recognises as meetings (plus `archive/` and
  `failed-captures/`), never the whole folder, because the folder may be inside an
  Obsidian vault.

## D11. QA runs the real UI against the real backend, never against your data
- Tauri has no WebDriver on macOS. So `margin --dev serve` exposes the same command
  functions over a localhost HTTP bridge, and `scripts/e2e/run.mjs` drives the built UI
  in headless WebKit through a small IPC shim.
- The bridge refuses permission prompts. Tests run with a sandbox `HOME` and
  `MARGIN_HOME`, so test voices never reach `~/.minutes/voices.db`.

## D12. Capture simulation exists only in debug builds
- `MARGIN_SIMULATE_CAPTURE=<wav>` replaces the microphone with a file, plus optional
  stems and a live-transcript script. That lets record → live transcript → stop →
  process be tested without TCC.
- It is compiled into debug builds only (`cfg!(debug_assertions)`). Release builds
  ignore the variable.

## Settings parity

The full comparison with upstream is in `docs/parity/settings.md`.

### D13. Add only the settings a meeting notepad needs
- Options: copy upstream's panel (about 80 controls in six tabs), or add the settings that
  change a meeting's result.
- Pick: **the second**. Margin adds ten:
  - keep audio
  - microphone
  - stop after silence
  - call suggestions
  - open at login
  - meeting language
  - speaker separation
  - names and words to spell right
  - summary language
  - summary instructions
- Dictation, Coach, the command palette, the terminal, Parakeet and calendar stay out.
- Each new field in `AppSettings` is optional. A caller that does not send a field
  leaves its stored value unchanged. So an onboarding screen that does not know the new
  fields cannot reset them.

### D14. Summary instructions are a project template, not a file in `~/.minutes`
- Core reads extra prompt text only from a template. It looks for templates in
  `<cwd>/.minutes/templates/`, then in `~/.minutes/templates/`, then in the bundled set.
- Options:
  - (a) Write `~/.minutes/templates/`. That shares the file with the upstream app and
    breaks D3.
  - (b) Run Margin with its state directory as the working directory, and write
    `state/.minutes/templates/meeting.md`.
- Pick: **(b)**. The app, the processing worker and the QA bridge start in the state
  directory. The dev CLI keeps your shell's directory, because its arguments are
  relative paths.
- The template uses the slug `meeting`, the same as core's bundled default. A meeting
  file records `template: meeting`. That name resolves in every Minutes install, and it
  falls back to the bundled template when the instructions are cleared.
- Reset clears the state directory, so it also clears the instructions.

### D15. "Keep audio" deletes old audio for good
- D10 says delete means "move to the Trash". Audio retention is different. Its purpose
  is to free disk space and to keep less private audio, and the Trash keeps both.
- Pick: core's `retention` plan deletes the files. Transcripts and notes are never
  touched. The choices are Forever (the default), 30 days and 7 days. Failed and
  no-speech audio follow the same limit.
- Margin runs the cleanup when you change the setting and after each meeting is ready.
- Cost: with 7 days, "Recognise this voice" does not work on a meeting older than a
  week, because the voice sample comes from the audio.

### D16. Open at login is a LaunchAgent that opens Margin by bundle ID
- Options: `SMAppService` (needs a signed bundle, and it cannot be tested with a sandbox
  `HOME`), the autostart plugin (one more dependency), or a LaunchAgent plist.
- Pick: **a LaunchAgent** that runs `open -b com.akashmishra.margin --args --at-login`.
  It keeps working when the app moves. With `--at-login`, Margin starts in the menu bar
  and does not show its window. The e2e pass checks the file in a sandbox `HOME`.
- Reset turns it off.

### D17. A missing microphone falls back to the system default
- Core fails to start a recording when the chosen device is not connected.
- Pick: Margin checks the device before each recording. When the device is missing,
  Margin uses the system default and shows a toast. Settings marks the device
  "(not connected)".
- Calls take the mic from `recording.sources.voice`, which core reads in place of
  `recording.device`. Margin sets both.

### D18. No completion notification and no global recording shortcut yet (superseded)
- Superseded by D22 (notifications) and D23 (global shortcut), which the app-parity
  work added later the same day. The original reasoning:
- A macOS notification needs the notification permission and a signed app. A global
  shortcut needs a new plugin. Neither can be tested headless without a prompt.
- Margin already opens the finished meeting in its window, and the menu bar item starts
  a recording from any app.

## App parity

The full comparison is in `docs/parity/app.md`.

### D19. Add only upstream features that help a notepad, plus a few small extras
- Options: (a) copy every upstream surface; (b) take the upstream features that a
  Granola-like notepad needs, and skip the rest; (c) (b) plus small extras that upstream
  does not have.
- Pick: **(c)**. Margin adds action-item checkboxes, Summarize again, Copy as Markdown,
  notifications and sound cues from upstream. The extras are playback with click-to-play
  times, the people filter, a global shortcut and the menu-bar clock and recent meetings.
  Each extra uses data Margin already keeps (the `.wav`, attendees) and adds no new
  setting except the shortcut.
- Skipped: dictation, coach, palette, terminal, calendar, memo mode, sensitive meetings,
  mic mute, archive. The reason for each is in the parity doc.

### D20. Playback goes through Tauri's asset protocol with a per-file scope
- Options: (a) a custom URI scheme with our own byte-range code; (b) the asset protocol
  with a wide scope such as the meetings folder; (c) the asset protocol with an empty
  scope, and the backend adds one `.wav` when the meeting view asks for it.
- Pick: **(c)**. Tauri's asset protocol already serves byte ranges, which WebKit needs to
  seek. The page can read only recordings that the backend checked are inside the
  meetings folder.

### D21. Action items: frontmatter first, body checklist second
- Core writes structured `action_items` when its summary has them, and keeps a
  `- [ ]` checklist in the body. Some engines write only the checklist.
- Pick: show the structured items when present. Otherwise show the checklist lines under
  `## Action Items`. Ticking uses core's `set_action_item_status` for structured items
  (status and body line change together), and changes only the box for checklist items.
  The plain "Action Items" section is hidden when the block shows, so the list appears
  once.

### D22. Notifications only when the window is not in front, with no setting
- Upstream sends "processing complete" when the window is hidden or not focused, behind
  a setting that is on by default.
- Pick: the same rule, without a setting. macOS can turn off Margin's notifications in
  System Settings, so a second switch adds a choice for little gain. A click opens the
  meeting. The call notification has a **Record call** button.
- Not copied: upstream's reminder every 20 seconds and bringing the window forward. Both
  interrupt the call.

### D23. Global shortcut ⌃⌥⌘R, off by default
- Options: ⌘⇧R (already the in-window shortcut, but browsers use it for a hard reload),
  ⌘⇧M (upstream's memo key), ⌃⌥⌘R.
- Pick: **⌃⌥⌘R**, off by default. A global shortcut takes the keys from every app, so it
  must be rare and opt-in. It records a call (or in person, when that is the default
  kind) and shows the notepad; pressed again, it stops.

### D24. Sound cues are on by default
- Upstream plays the same four sounds by default, with one switch. They confirm a start
  or stop from the menu bar or the shortcut when the window is hidden.
- Pick: the same, stored in `prefs.json` as `mute_cues` so that a missing key means on.

### D25. People filter from attendee names
- Upstream has no library filter. Its related-people chips run a search.
- Pick: attendee names in the meeting view are links. A click shows a "With <name>" pill
  in the sidebar and lists only meetings with that attendee. No new control in the
  sidebar until a filter is active.

## Ask (chat with Claude)

### D26. Ask uses the user's own `claude` CLI, headless
- Options: (a) the Anthropic API with a key in Settings, (b) the `claude` CLI that
  Margin already uses for summaries, (c) Ollama.
- Pick: **(b)**. No key to store, and the user's own login and plan apply. Margin
  uses the binary chosen in Settings → Summaries, or else the one it finds.
- Ollama is not in v1 (docs/parity/chat.md).

### D27. Claude can read the meetings folder, and nothing else
- Options: (a) no tools, with context packed into the prompt (upstream), (b) read-only
  tools in the meetings folder.
- Pick: **(b)**. The working directory is the meetings folder, and the flags are
  `--tools Read,Grep,Glob --permission-mode dontAsk`. `dontAsk` denies every action that
  needs a permission prompt, and that includes reading outside the working folder.
  `--safe-mode`, `--setting-sources ""` and an empty `--strict-mcp-config` stop the
  user's CLAUDE.md, hooks, plugins and MCP servers from loading.
- Margin does not send `--allowedTools`: a bare `Read` rule would also approve reads
  outside the folder.
- If `claude --help` does not show `--tools`, `dontAsk` and `--resume`, Ask refuses to
  run and tells the user to update Claude Code.

### D28. One conversation per meeting, plus one across all meetings
- A meeting chat puts the whole meeting file in its first prompt. The chat across all
  meetings puts a list of meetings (date, title, file) in its first prompt, and Claude
  uses Grep and Read.
- Follow-ups use `--resume` with the saved session ID. If Claude no longer has the
  session, Margin starts a new one and replays the last turns.
- History is saved in `state/chat/`, so it survives a restart. **Clear** deletes one
  conversation. Reset wipes `state/` and stops any answer in progress first. Move to
  Trash deletes that meeting's chat.

### D29. The panel docks on the right, over the transcript
- Options: a page of its own, a bar at the bottom of the meeting, a docked panel.
- Pick: **a docked panel**, opened with ⌘J, from the sidebar ("Ask about your
  meetings") or from a meeting ("Ask about this meeting"). A switch in the panel picks
  "This meeting" or "All meetings". Source links open a meeting and keep the panel open,
  so you can read the answer and the meeting together.
- Replaced by D50: Ask is now a bar at the bottom.

### D30. Calm states
- Not installed, not signed in and too old each show one sentence that says how to fix
  it, plus **Check again**.
- After 10 s the panel shows the time. After 60 s it suggests a narrower question.
  After 5 minutes Margin stops the turn.
- Stop keeps the partial answer, marked "Stopped.".

## Performance and onboarding

### D31. Measure first, keep only what the numbers support
- The numbers are in `docs/perf.md`, with the scripts that produced them.
- Kept: the jobs-watcher change, the library cache, faster search, lazy views and
  fewer re-renders. Each one has a before and after figure.

### D32. The jobs watcher reads the archive only when something changed
- Context: minutes-core never prunes `jobs/archive/`, so it has one file per processed
  meeting. The watcher read and parsed all of them every second. With 600 meetings the
  idle app used 2.1% CPU.
- Options:
  - (a) Poll less often. The UI then notices a finished meeting later.
  - (b) Prune the archive. That changes core's data, which the CLI also reads.
  - (c) Each second, read only the active job files and the timestamps of the archive and
    drafts folders. Do the full listing only when one of them changes.
- Pick: **(c)**. Core writes job files by rename, so every change moves a folder
  timestamp. `list_jobs` still runs every second, so a job whose worker died is still
  re-queued.

### D33. The library list is cached by file size and modification time
- The cache lives in memory and is rebuilt on each list. Entries for files that are gone
  drop out. A change that keeps both the size and the modification time is missed. That
  needs a same-size write in the same nanosecond, and Margin and core write by rename.

### D34. Onboarding: five short steps, every one with a default
- Steps: You → Setup (folder and model together) → Permissions → Summaries → Ready.
- Return continues on every step. A user can finish with Return alone.
- Folder and model share a page. Both have good defaults (Documents, Balanced), and the
  download starts one step earlier.
- The download runs in the background. Nothing waits for it. The Ready step and Home show
  its progress, and recording starts working when it finishes. Before, the last step
  blocked until the download finished.
- The Ready step shows the three ways to start a recording: the window button, the menu
  bar and the shortcuts.
- Summaries still default to None (D6).

### D35. No microphone level check during onboarding
- A level meter must open the microphone. That shows the macOS prompt if access is not
  decided yet. If access is already granted, it records real audio in a test run, which
  the QA rules forbid.
- Pick: **no meter**. The live view's rule already shows the level during the first
  recording. Add a meter later, shown only after `microphone == granted`.

### D36. Release profile: fat LTO in one codegen unit
- Options: keep `lto = "thin"`, or use `lto = "fat"` with `codegen-units = 1`.
- Measured (`docs/perf.md`): the app is 11% smaller (39.3 MiB → 35.0 MiB). Command
  latency and processing time are the same within noise. A release build after a small
  change takes 175 s instead of 99 s.
- Pick: **fat LTO, one codegen unit**. Release builds are only for shipping; day-to-day
  work uses debug builds, which this does not change.
- Not picked: `panic = "abort"`. A panic in one command would then end the whole app
  instead of failing that command.

### D37. Measured and dropped
- **Preloading the notepad font.** The font was loaded about 100 ms after navigation with
  and without the preload, so the change was removed.
- **Code-splitting Settings and Onboarding** is kept, but only for size: the startup
  chunk is 8% smaller (194 → 179 KB). Time to the first `boot` call did not change
  measurably (about 55 ms either way under the same load).

## Updates and distribution

### D38. Auto-update with Tauri's updater, installed on restart or quit
- Options: (a) Sparkle, as benchbar uses; (b) Tauri's updater plugin; (c) only
  `brew upgrade`.
- Pick: **(b)**. It is built for Tauri apps and needs no extra framework in the bundle. It
  checks one `latest.json` on the latest GitHub release and verifies a minisign signature
  against the public key in `tauri.conf.json` before it installs anything. Sparkle's EdDSA
  keys stay benchbar's.
- Behaviour: the first check is 20 s after launch, then one every six hours. A newer
  version downloads in the background. Margin then shows "Margin X is ready" with
  **Restart to update** in the toolbar, in the menu bar and in Settings → Updates. If you
  do nothing, it installs when you quit. It never installs or restarts during a recording.
  Settings has one switch to turn checking off.
- The update archive is packed after the app is notarized and stapled, so an update is
  the same notarized app that the DMG has.
- Only a published release is "latest", so a draft never reaches anyone's app.

### D39. Homebrew cask in askysh/homebrew-tap, updated on publish
- `brew install --cask askysh/tap/margin`. The cask has `auto_updates true`, so brew
  leaves updates to the app (D38).
- `.github/workflows/homebrew-tap.yml` runs when a release is published. It checks the
  DMG against `SHA256SUMS`, renders `packaging/homebrew/margin.rb`, runs brew style, audit,
  install and uninstall, and opens a pull request on the tap that merges itself. This is
  the same flow as benchbar's.
- `uninstall` unloads the login item and quits the app. `zap` removes Margin's own
  folders. It never removes the meetings folder.

### D40. The meeting opens when the transcript is ready; the summary follows
- Before: core's pipeline wrote the summary before the job finished, so a long meeting
  waited for it. On an 80-minute meeting, Claude ran for 300 s and then hit core's limit,
  so the meeting waited five minutes and got no summary.
- Now: the processing worker runs with summaries off. When the meeting is ready, Margin
  opens it and writes the summary in the background with the engine from Settings. The
  meeting view says "Writing the summary" and fills it in when it lands. Margin holds the
  file's lock during the rewrite. Notes typed meanwhile go into a draft, as in D43, and
  into the file when the summary ends (since 0.0.10: before, the saves waited behind the
  lock, and a Quit lost them). A draft that a Quit left goes into the file at the next
  launch.
- Claude gets 15 minutes for a summary instead of 5, because nothing waits for it now.
- Cost: core's LLM speaker naming (it guesses names from the notes during the summary
  step) no longer runs during processing. Renaming a speaker once, with voice memory,
  still names them in later meetings.

### D41. The live transcript uses the chosen model
- **The Best part is superseded by D52.** With Best, the live transcript uses Balanced
  (`small`), not `base`.
- Core's live sidecar defaults to the dictation model ("base"), which Margin never
  downloads. With "small" chosen, the live sidecar found no model and wrote no lines: an
  80-minute meeting had an empty live transcript.
- Now `live_transcript.model` is the chosen model. For "Best" (large), which is too slow
  to keep up live, it is "base", and Margin downloads it too.

## 0.0.3: the meeting is usable right after Stop

### D42. The meeting opens when core writes the file, before speakers are separated
- Context: an 80-minute call waited 39.6 minutes after Stop. Core writes the meeting file
  when transcription ends and sets the job to `transcript-only` (jobs.rs:1710). Then it
  separates speakers and rewrites the file once, at the end. Margin waited for Complete.
- Options: (a) wait for Complete, as before; (b) an "Open transcript" button at
  `transcript-only`, as upstream's app does; (c) go to the meeting by itself at that point.
- Pick: **(c)**. The processing view becomes the meeting view when the job has an output
  file and is at `transcript-only` or later. A status line says "Finishing: separating
  speakers…". The view reads the file again at each job stage, in place, so the scroll
  position and notes being typed stay. The sidebar shows the meeting once, as its job row,
  until it is done.
- Speaker rename, title, action items, Summarize and Move to Trash stay locked until the
  job is done. The backend refuses them too (`processing::ensure_not_processing`), because
  core's last rewrite fails if the file changed after it was written.

### D43. Notes typed during processing go into the job's notes draft
- Before: the meeting view locked the notes while processing, because a write to the file
  made core's last rewrite fail.
- Now: `save_notes` writes the job's notes draft (`drafts/<job>.md`) while a job can still
  write the file, or while the draft is not in the file yet. `processing::finish` puts the
  draft in the file when the job completes. A lock makes sure that an edit can never land in
  a draft that was already moved. While the draft exists, the meeting view shows it, not
  core's copy of the notes.
- The Obsidian guard in `finish` now compares the file with the notes that were queued with
  the job (`user_notes`), not with the draft. Before, an edit during processing would have
  looked like an outside edit, and been dropped.
- An empty draft is kept. It means that the notes were cleared.

### D44. The live transcript is the draft after Stop
- Stop saves the live lines, with their You / Them guesses, to `drafts/<job>.live.json`.
  Stop reads the live transcript one more time first, so the last utterance is kept.
- The processing view shows them at once as "Draft transcript", with the note "Draft from
  the live transcript; the final transcript replaces it." The file survives a restart, and
  `finish` removes it with the notes draft. A failed job keeps both until a retry succeeds.
- The draft is for reading only. It is not the final transcript (see
  docs/research/live-transcription.md, option 3).

### D45. A debug-only hold for the e2e run
- In debug builds, the worker waits at "separating speakers" while
  `$MARGIN_HOME/e2e-hold-speakers` exists (two minutes at most). The e2e run uses it to look
  at a meeting that is open while core still processes it. Release builds ignore the file.

## 0.0.4: transcribe during the meeting

### D46. A minutes-core fork with one patch
- **Superseded by D48 (0.0.5).** Upstream merged the patch, and Margin no longer uses the
  fork.
- Rolling transcription needs core to take transcript work from the host. Core v0.32.1
  always transcribes the whole recording after Stop (UPSTREAM-PATCHES.md #11).
- Options: (a) wait for upstream; (b) a `[patch]` on the tagged core; (c) a fork with the
  patch, pinned by commit, and the same patch sent upstream.
- Pick: **(c)**. `minutes-core` comes from `askysh/minutes`, branch
  `margin/v0.32.1-rolling`: the v0.32.1 tag plus one commit, pinned by its SHA in
  `src-tauri/Cargo.toml`. The same patch is proposed upstream as a pull request on
  `silverstein/minutes`.
- The fork changes no dependency, so `Cargo.lock` is still seeded from upstream's lock at
  the tag, and the `ort` pin stays. `scripts/bump-upstream.sh <tag> <commit>` moves to a new
  tag once the patch is rebased in the fork (docs/development.md, "Updating minutes-core").
- When upstream ships the patch, `scripts/bump-upstream.sh <tag>` goes back to upstream by
  tag. If upstream declines it, Margin keeps rebasing one commit per core release.
- What the patch adds (core API):
  - `transcript_checkpoint::transcribe_span` transcribes a span of one source with the
    final pass's chunking and settings.
  - `jobs::queue_live_capture_with_transcript_checkpoint` queues a capture with those
    spans.
  - The final pass reuses a span only if its audio digest and settings fingerprint match
    the final file and settings. Otherwise it transcribes that range again.

### D47. Rolling transcription
- **"Fast and Balanced only" is superseded by D52.** Rolling transcription now works with
  Best too. The 4× estimate below was not a measurement.
- While a meeting records, `rolling.rs` transcribes each source (the mic and call stems,
  or the in-person recording) in pieces of about 2 minutes. At first each piece ended at
  the quietest 100 ms of its last 15 s. D49 replaces that cut. At Stop, the pieces go to
  the job, and core transcribes only the rest.
- Fast and Balanced only. Best (large-v3-turbo) needs about 4× the compute of Balanced,
  and cannot keep up on a MacBook Air (docs/research/live-transcription.md).
- Settings → Recording → "Transcribe during the meeting", on by default. With Best it is
  off and cannot be changed.
- It must never risk the capture:
  - The thread only reads the growing files. It runs at utility priority.
  - A failed piece is dropped, and the final pass transcribes that range.
  - If it falls more than 8 minutes behind, or a piece panics, it stops for the rest of
    the meeting.
- Stop waits up to 20 s for a piece that is being transcribed, because the final pass
  would take longer to redo it.
- A title typed during the meeting changes the transcriber's hints. Pieces made before the
  change no longer match, and core transcribes their range again after Stop. **Changed by
  D60:** rolling now does those pieces again during the meeting.
- Measured with `margin --dev rolling-job` on the synthetic calls, Balanced (details in
  docs/research/live-transcription.md, "Rolling transcription in the app"):
  - 20-minute call: the transcript is ready 6.9 s after Stop, against 78 s without
    rolling. Complete: 42 s against 114 s.
  - 60-minute call (played at 3× real time): ready 6.5 s after Stop, against 236 s.
    Complete: 109 s against 341 s. The speaker passes are now most of the wait.
  - WER is the same: 8.4% against 8.3% (20 min), 8.3% against 8.3% (60 min).
  - Core accepted every piece (20 of 20, 63 of 63).
- Not measured yet: GPU, battery and heat during a real call, with the live transcript
  running at the same time.

## 0.0.5: no fork

### D48. Back on upstream minutes-core
- Upstream merged the transcript checkpoint patch (UPSTREAM-PATCHES.md #11) as
  silverstein/minutes PR #1316, merge commit `209265f` on main. No tag has it yet. The
  latest tag is v0.32.1.
- Options: (a) stay on the fork until upstream ships a tag; (b) pin upstream main by
  commit.
- Pick: **(b)**. `minutes-core` comes from `silverstein/minutes`, pinned by
  `rev = "209265fac94763d45171acb284c258eff6718690"`: v0.32.1 plus 6 commits. The core
  code at that commit is the same as the fork commit that 0.0.4 used, so rolling
  transcription needs no change.
- `Cargo.lock` is seeded from upstream's lock at that commit. It still has ort
  2.0.0-rc.10, so the `ort` pin stays.
- `scripts/bump-upstream.sh <ref>` takes a tag or a full commit SHA. For a commit, it
  makes sure that the commit is on upstream main and after the latest tag.
- Settings shows the core as "v0.32.1 + 209265f", not as a tag that does not have the
  patch.
- When a tag with the patch ships, run `scripts/bump-upstream.sh <tag>` to go back to a
  tag pin. The askysh/minutes fork is no longer used.

## 0.0.7: pieces that match the final pass

### D49. A rolling piece ends where core's chunker resets
- **Changed by D102:** core v0.34 accepts a piece only at decode-group cuts. Pieces now end
  at the cuts of core's `DecodePlan`, and Margin no longer copies the chunker.
- New fact: on the owner's real 80-minute call, the transcript from rolling pieces was
  different from the whole-file pass in about 12% of the words. Whisper on this Mac gives
  the same words for the same audio: two whole-file passes gave the same transcript. So
  the cut caused the difference.
  - Core's chunker reads 100 ms windows, counted from the first sample of the audio it
    gets. Its noise floor changes with the audio.
  - A piece that starts at any sample moves that grid and starts the noise floor again.
    The chunks move by up to 0.1 s, and whisper gets other audio. Words at the cuts were
    lost, and words changed in every piece.
- Options: (a) keep the quietest-100 ms cut; (b) cut only where the chunker resets, with
  Margin's own copy of the chunker's rules; (c) wait until core makes its chunker or a cut
  helper public.
- Pick: **(b)** now, and **(c)** when upstream ships it (UPSTREAM-PATCHES.md #16).
  `piece_cut.rs` cuts on the stem's 100 ms grid, at a point where the chunker is back in
  its first state:
  - after a chunk of 1 s to 45 s, when 800 ms of silence closes it: the chunk's end plus
    12,800 samples;
  - at the end of a 45 s chunk, which the chunker splits without a pause.
- Which reset point:
  1. the longest pause that ends at most 15 s before the target length (2 minutes), or
     later;
  2. else the first 45 s split in that range;
  3. else wait for more audio, up to 1.5 × the target, and then take the latest reset
     point in the piece;
  4. with no reset point at all, the quietest 100 ms of the last 15 s, on the grid.
  With no speech at all, the cut is at the target.
- Pieces start at sample 0, and every cut is a reset point. So each piece, and the audio
  after the last piece, gets the same chunks as the whole stem.
- Measured:
  - Core's own capture checkpoint with the same rule (silverstein/minutes#1319 plus this
    fix), on the real call: the same transcript as the whole-file pass, word for word
    (5,106 of 5,106 and 4,402 of 4,402 words). The transcript was ready 9 s after Stop,
    against 29 minutes.
  - Margin's rule on the same two stems, with core's chunker: 40 and 42 pieces. Every
    chunk is the same as in the whole-stem pass (286 and 431 chunks).
- Risk: if core changes its chunker, Margin's copy cuts in the wrong place. Then pieces
  are still accepted, but their words differ from the final pass. The test
  `margin_chunker_is_cores_chunker` compiles core's `detect_meeting_vad_chunks` from the
  pinned source and compares it with Margin's copy. It fails when the two differ.
  `scripts/bump-upstream.sh` runs the tests, so a new core with another chunker fails
  there. The test reads core's code from Cargo's checkout. That code is not copied into
  this repository.
- Limits: two cuts are not reset points. In a long silence, the next piece starts with
  the first noise floor, and the whole stem has the floor that the silence gave it. The
  two come close within seconds of silence, and in digital silence they become equal.
  The quietest-100 ms fallback can move the chunks near it. Both are rare in a call.

## Window layout

### D50. Ask is a bar at the bottom that opens upward
- New fact: the owner uses Margin in a narrow window beside the browser. There, the panel
  of D29 covered most of the notes, and the owner asked for a bar at the bottom that
  opens when you click it.
- Options: (a) keep the docked panel; (b) a page of its own; (c) a bar at the bottom.
- Pick: **(c)**. Closed, Ask is a bar at the bottom of the meeting and the home page. A
  click or ⌘J opens it upward into a sheet, with the question field where the bar was.
  Esc, the chevron or a click outside the sheet closes it.
- With a transcript column, the bar and the sheet sit over the notes column, so the
  transcript stays in view. Source links still open a meeting and keep the sheet open,
  as in D29.
- The sheet stays mounted when it is closed. An answer keeps streaming, the bar shows
  that Claude is working, and a question you started to type waits in the bar.
- The bar is not shown while you record or while a meeting is processed, so nothing
  covers your notes. ⌘J still opens Ask there.
- The sidebar row "Ask about your meetings" and the meeting's "Ask about this meeting"
  link are removed. The bar replaces both.
- Ask checks the `claude` CLI only when you first open it, not at startup.

### D51. A narrow window is a notepad
- New fact: the same use, beside the browser. The window could not go below 820 px, and
  under 900 px a page rule gave the home page three columns. The home page text then got
  about 250 px.
- Options: (a) keep 820 px and fix the rule; (b) a smaller window with a layout for it,
  as other meeting notepads do.
- Pick: **(b)**. The window can go down to 440 px.
  - ⌘\ or the button right of the traffic lights hides and shows the sidebar. Margin
    remembers the choice.
  - Under 760 px, the sidebar is a drawer over the notes. A meeting picked in the drawer
    closes it.
  - When the page is under 820 px, a meeting, a recording and a processing view show one
    column. A switch above it picks Notes or Transcript. The notes column is hidden, not
    removed, so the caret, the scroll and the audio player stay.
  - Settings in a narrow window shows its sections as icons only.
- The page rule that gave the home page three columns is fixed.

## Rolling transcription with Best

### D52. Rolling transcription works with Best, and Best's live transcript uses Balanced
- New fact: D47 kept Best out because of an RTF of about 1.7. That number came from "4.2×
  the compute of `small`" on synthetic audio. It was not measured on real audio. On
  2026-11-09 the owner measured it on a MacBook Air M4 (16 GB, debug build) with
  `margin --dev rolling <wav> 120`. The input was 11 minutes of a real call, both stems,
  with Hindi and English mixed:

  | Model | RTF | Work left after Stop | Lines | Garbled non-Latin lines |
  |---|---|---|---|---|
  | `small` | 0.463 | 50.8 s | 148 | 9 |
  | `large-v3-turbo` | 0.729 | 58.5 s | 224 | 0 |
  | `large-v3-turbo-q5_0` | 0.735 | 59.2 s | — | — |

  Turbo keeps up. `small` writes garbled Devanagari on this call and drops content.
  The q5_0 model is not faster, so Margin does not add it.
- Options:
  - Rolling with Best: (a) keep it off, (b) turn it on.
  - The live model for Best: (a) keep `base`, (b) `small`, (c) turbo.
- Pick: **rolling on with Best**, and **`small` (Balanced) live**.
  - Rolling with Best was checked at real time with the live transcript running at the
    same time (below). It kept up, and it did not change the live transcript.
  - `small` live has 2.4 points less WER than `base` live (9.3% against 11.7%), and it
    costs 390 MB more memory. On the Hindi and English call, `small` still garbles some
    Hindi lines. `base` was not measured on that call. Turbo live lagged and lost lines at 3× (docs/research/live-transcription.md),
    and it would share the GPU with rolling turbo.
- Measured at 1× real time, the same 11 minutes (41:00 to 52:00 of the call), debug
  build, on AC power. `margin --dev rolling-job` with Best and `margin --dev live-replay`
  with `small` ran at the same time, in two sandboxes:

  | | Best, rolling off | Best, rolling on |
  |---|---|---|
  | Stop to transcript ready | 428.4 s | **50.6 s** |
  | Stop to Complete | 457.4 s | 77.6 s |
  | Pieces made / failed / accepted by core | — | 10 / 0 / 10 |
  | Stop waited for a piece | — | 0.2 s |
  | Rolling compute during the meeting | — | 298 s for 660 s |
  | Rolling stopped itself (8 minutes behind) | — | no |
  | Transcript against rolling off | — | the same, word for word (1,629 words) |

  | Live transcript (`small`) | Alone | With rolling Best |
  |---|---|---|
  | Lines | 54 | 54 |
  | Text | — | the same, word for word (1,575 words) |
  | Extra time before a line shows (median, p90, max) | — | 0 s, 6.6 s, 8.1 s |
  | Peak memory | 798 MB | 806 MB |
  | GPU busy (median of 5 s samples, 27% with nothing running) | 12% | 95% |

  The rolling process used 4% CPU on average and up to 2.0 GB of memory during the
  meeting. No thermal warning was recorded.
- Measured on battery on 2026-11-09, the same Mac, debug build, screen on, no other work.
  The input was the whole 80-minute call (4,832 s, both stems) at 1× real time, with
  rolling and the live transcript (`small`) at the same time. Balanced ran on 15 minutes
  of the same call (41:00 to 56:00) after an 18-minute rest. The "matched" column is Best
  on the same 15 minutes. A sampler read `ioreg` (battery charge in mAh, system power,
  GPU) and `ProcessInfo.thermalState` every 10 s:

  | | Best, 80 min | Best, matched 15 min | Balanced, 15 min |
  |---|---|---|---|
  | Battery per hour (of 4,061 mAh) | 26% | 25% | 24% |
  | System power (mean; 3.8 W with nothing running) | 13.4 W | 13.0 W | 15.0 W |
  | GPU busy (median) | 98% | 99% | 67% |
  | Thermal state | "fair" for 82% of the samples, from minute 4 | "fair" | nominal |
  | Peak memory of the processes | 2.6 GB | 2.6 GB | 1.7 GB |
  | Pieces made / failed | 76 / 0 | — | 14 / 0 |
  | Stop to transcript ready | 156 s | — | 21 s |
  | Stop to Complete | 351 s | — | 58 s |

  - Best uses about the same charge as Balanced. The GPU runs at full power with both
    models. Best keeps it busy for longer, at lower clocks.
  - The thermal state never went past "fair", and rolling did not fall behind.
  - The final transcript of the whole call had 11,784 words and no garbled lines. The
    saved Balanced transcript of the same call had 9,667 words and 9 garbled lines.
  - The live transcript (`small`) stayed 3 to 7 s behind the audio for the whole call.
    It garbled 35 of its 456 lines on the Hindi parts.
- Upgrade: a Best user from 0.0.8 has `base` but not `small`. Margin downloads `small` at
  launch in the background. Recording does not wait for the live model
  (`models::ready_to_record`). Until `small` is there, the live transcript uses `base`.
- Costs and risks:
  - The GPU is busy for most of the meeting. That costs battery, and on a fanless MacBook
    Air it adds heat. Measured on battery (below): Best uses about the same charge per
    hour as Balanced, and the Mac stays at the "fair" thermal state.
  - In the app, both models are in one process: about 2.7 GB at peak, plus the app.
  - A slower Mac than the M4 can fall behind. Then rolling stops itself (D47), and Best
    transcribes the rest after Stop, as before.
  - The switch "Transcribe during the meeting" can turn it off.

## The recording chip

### D53. A recording chip takes the place of the window during a recording
- New fact: after a real meeting, a user said the full Margin window during a recording
  is "too invasive". They asked for a small recording sign at the edge of the screen,
  with the notes one click away.
- Options:
  - What shows during a recording: (a) the window, as before; (b) a small chip, and the
    window only when you ask for it.
  - The design: three prototypes. A, "Quiet pill": a dot and the time, with Stop and
    Notes on hover. B, "Edge tab": a narrow tab with a level rule. C, "Proof of life":
    two level lanes, the latest line and a quick-note field.
  - The window at Stop: (a) it comes back on the processing view; (b) it stays away.
- Pick: **(b), design A**, with two parts from C.
  - When a recording starts, the window hides and the chip slides in at the right edge
    of the screen, about a third of the way down. Settings → Recording → "Show the
    recording chip" turns it off. It is on by default. Off keeps the window as before.
  - The chip shows while a recording runs and the main window is not visible: hidden,
    minimized, or closed to the menu bar. When the window shows, the chip goes. A
    click on the chip brings the window back on the live notes, with the caret at the
    end. The live view has a control that shrinks the window to the chip.
  - From C: Stop needs two clicks. The first click arms it ("Stop?") for 3 s. The dot
    stays red while Margin records, also when no sound comes in.
  - Left out: pause (Margin has no pause), the you and them levels (the recorder sends
    one mixed level) and the quick note (a click opens the notes).
  - A Start from the menu bar, the global shortcut or a notification no longer brings
    the window forward when the chip is on. If the Start fails, the window comes
    forward with the error.
- Pick for Stop: **the window stays away**. At Stop the chip says "Saving", then slides
  out. The window goes to the processing view and then the meeting, as before, but it
  does not come forward. The call can still be on when you press Stop, and a window that
  jumps forward takes the keyboard from it. The "meeting ready" notification opens the
  meeting, and so does the menu bar. If the Stop fails, a notification says why.
- The window:
  - A second webview window, `chip`, from its own page `chip.html` and its own
    capability (`core:event:default` only). It draws its states from the recorder's
    events, as the main window does.
  - Transparent, with no frame and no shadow (the page draws the shadow). The level is
    the status bar level, so it stays over other windows. It joins all Spaces (but not
    another app's full-screen Space, see the real-app check below), stays
    out of ⌘` and Mission Control, and does not hide when Margin hides.
  - It is shown without becoming the key window, so the call app keeps the keyboard
    when the chip appears. At Start, Margin hides itself if it is the active app, so
    macOS gives the keyboard back to the app you were in.
  - It is a plain window, not a non-activating panel. tao's window class has its own
    state, so it cannot become an NSPanel after it is made, and `tauri-nspanel` is a new
    crate. So a click on the chip makes Margin the active app. The chip gives the
    keyboard back when the pointer leaves it, after a click, and on Escape.
  - The window follows the size of the pill, so no empty part of it takes clicks meant
    for the app behind. WebKit can send no hover events to a window of an app that is
    not active, so Margin also checks where the pointer is, 10 times a second, while the
    chip shows.
  - A drag moves the chip up and down only, inside the visible part of the screen. The
    arrow keys move it too. Margin keeps the place as a fraction of the screen height, so
    it suits a different display.
- Silence: the recorder does not report a silent mic. The chip says "No sound comes in"
  for 8 s when the level stays at zero for 20 s of recording, then keeps a mic mark.
  Quiet room noise is above zero, so a quiet moment does not set it off.
- Costs and risks:
  - A click on the chip activates Margin for a moment, which a non-activating panel
    would not do.
  - The design's green track along the screen edge during a drag is left out. The
    window is only as tall as the pill, so it has no room for the track.
  - A display that goes away while the chip shows keeps the chip where macOS puts it.
    The next time the chip shows, it uses the saved place.
- Real-app check on 2026-11-10 (debug build in a sandbox, a MacBook Air M4, TextEdit as
  the call app, clicks and keys sent with CGEvent):
  - Passed: Start from the window and from ⌃⌥⌘R hides the window and gives the keyboard
    back to TextEdit. Hover opens the chip while TextEdit is active. The window shrinks
    back after a hover. Two-click Stop arms and resets. A click opens the notes. ⌘W, ⌘M
    and ⌘H bring the chip back. A drag moves y only and stops at the menu bar and the
    Dock. The place survives a restart. Stop from the chip saves, keeps the window away
    and keeps the notes. "No sound comes in" shows. With the chip off, Start keeps the
    window.
  - Fixed: a click on the chip left Margin as the active app with no window. The chip
    asked for the focus back only when its page had focus, which a borderless window
    never has. A right-click opened the web view's menu.
  - **Open: the chip does not show over a full-screen app.** The collection behaviour
    `FullScreenAuxiliary` lets a window join the full-screen Space of its own app only.
    A window of a regular app shows over another app's full-screen Space only as a
    non-activating panel, or when the app is an accessory app. The options are
    `tauri-nspanel` (a new crate), or the accessory activation policy while the chip
    shows (no Dock icon during a recording). This needs a decision.
  - Not checked: VoiceOver, reduced motion, a second display, a real call app.

## minutes-core options at 209265f

### D54. Show "Hide Margin from screen sharing", and leave the other core options out
- New facts:
  - minutes-core's `privacy.hide_from_screen_share` defaults to `true`, and Margin writes
    that value into every `config.toml`. No Margin window applied it, so the file said
    that Margin was hidden from screen sharing, and it was not. Core only stores the key.
    The app that owns the windows must apply it.
  - docs/parity/settings.md skipped the setting because Margin shows no live coaching.
    But Margin shows your notes and the live transcript during a call, and they are
    private too.
  - Reports say that macOS 15 ScreenCaptureKit ignores `NSWindow.sharingType = none`.
    A check on this Mac (macOS 27.2) says that it works here (see below).
- Options for the screen sharing key:
  - (a) Keep it unused.
  - (b) Apply it, with a switch that is off by default.
  - (c) Apply it, with a switch that is on by default, as core and upstream do.
- Pick: **(b)**. Settings → General → Privacy → "Hide Margin from screen sharing". It is
  off by default. When it is on, people on a call do not see your notes when you share
  your screen.
  - It uses Tauri's content protection on the main window and on the recording chip.
    A change applies at once to the open windows (`screenshare.rs`).
  - Why off: screenshots leave Margin out too, and so does a screen share that is meant
    to show Margin. The owner takes screenshots of Margin to report problems. A setting
    that hides the app from them must be a choice, not a surprise after an update.
  - Margin keeps the switch in its own prefs (`hide_from_screen_share`) and copies it
    into `privacy.hide_from_screen_share` on every load and save. Every config that Margin
    wrote before says `true`, so the file cannot tell a choice from a default.
- Real-app check on 2026-11-10 (debug build in a sandbox, macOS 27.2): a ScreenCaptureKit
  capture of the display, with and without the Margin window. With the key on,
  0 of 361 sampled pixels in the window changed, so the capture had already left the
  window out. With the switch off in `config.toml`, 361 of 361 changed. Not checked: the
  recording chip, macOS 14 and 15, a real call app. The e2e pass checks that the switch
  writes the key and asks the windows to change.
- Left out, with the reason:
  - `transcription.engine = "parakeet"`: core marks it a "dormant subprocess contract".
    At 209265f every platform resolves it to Whisper.
  - `transcription.engine = "sherpa"` (Parakeet v3): it needs the `engine-sherpa`
    feature, a separate sherpa plugin library from upstream built and signed with
    Margin, and a model of about 665 MB. Parakeet v3 covers 25 European languages, not
    Hindi and not most of the languages in Margin's language list. Without all of these,
    core falls back to Whisper.
  - `transcription.engine = "apple-speech"`: live transcript only. Batch transcription
    falls back to Whisper.
  - `transcription.noise_reduction`: it needs the `denoise` feature, which Margin does
    not compile. It does nothing.
  - `transcription.vad_engine = "ort-silero"`: it needs the `vad-ort` feature and an
    ONNX model. Upstream found regressions on real meetings and does not use it by
    default.
  - `transcription.name_correction = "conservative"`: it works, but upstream keeps it off
    "until a real-audio evaluation", and it can change a name to a wrong one. Not tried on
    mixed-language meetings.
  - `transcription.apple_speech_shadow`: measurement only. It never changes a transcript.
  - `diarization.model = "community-1"` and `diarization.embedding_model = "cam++-lm"`:
    opt-in in core, not in upstream's own Settings, and not measured on Margin's audio.
    A new embedding model changes voice match scores, so saved voices can stop matching.
  - `diarization.stem_correlation_threshold`: a number to tune, not a choice. If the
    laptop-mic case needs a change, Margin should change the default after a measurement.
  - `call_detection.stop_when_call_ends`: core does not read it. Upstream's app
    implements it. Core's check finds a running call app, not a call, so Margin cannot
    tell when a call ends.
  - `call_detection.auto_record`, `consent.*`, `calendar.*`, the API-key summary engines,
    `summarization.ollama_url`: no new fact since D9 and D13.
  - `recording.max_duration_secs`, `retention.keep_pinned_audio`, `identity.aliases`,
    `transcription.partial_max_secs`, `live_transcript.backend`: core defaults are good,
    Margin has no pins or calendar, or the option is for developers.

### D55. Ask before Quit while a meeting is processing
- New fact: on 2026-11-10 the owner quit Margin from the menu bar while a 62-minute call
  was 82% through transcription with Best. The worker runs in its own process group and
  should outlive Margin, and it did outlive an earlier Quit that day. This time it
  stopped 10 s after the Quit, with no crash report and no log line. The next worker
  found the job "crashed while transcribing" and transcribed both stems again from the
  start. About 100 minutes of work were lost, and the meeting was ready 2 h 47 min after
  Stop. The cause of the stop is not known.
- Options:
  - (a) Keep Quit as it is, and fix the cause when it is found.
  - (b) Ask before Quit while a job is queued or processing.
  - (c) Make a retry resume where it stopped. That is a change in minutes-core, sent
    upstream as an issue first.
- Pick: **(b)** now, and (c) upstream. Quit from the menu bar or with ⌘Q asks "Margin is
  still transcribing" and names the meeting. **Keep Running** is the default button.
  **Quit Anyway** quits as before. A recording is saved before the question, as before.
  `processing::confirm_quit`, `tray::quit`.
- The question says that transcription "can" start again from the beginning, because a
  Quit does not always stop the worker.

### D56. An Apple Speech live transcript, in Margin's own code
- New facts (2026-11-10):
  - During a call, Margin was still transcribing the previous call with Best on the GPU.
    Core's Whisper live transcript shares the GPU, and it dropped 103 utterances.
  - The owner's meetings mix Hindi and English. On the 11-09 meeting, the Whisper live
    transcript (Balanced) wrote garbled Devanagari for the Hindi parts. Apple Speech with
    `hi-IN` wrote them as Hinglish in Latin letters ("Granola ka jaise nahin hai ab side
    mein ek chota sa icon bas dikhta hai") and kept the English. `en-IN` dropped most of
    the Hindi. Both took under 2 s for 91 s of audio.
  - Streamed at real time, an Apple Speech line arrived 1 to 4 s after its utterance
    ended. Apple Speech closes a line at a pause, so a line can cover up to 30 s.
  - minutes-core has Apple Speech code, but at 209265f a recording's live transcript
    always uses Whisper ("Apple Speech runs only in standalone live transcript"), and it
    needs a signed XPC service that Margin does not ship.
- Options:
  - (a) Wait for upstream.
  - (b) Margin's own helper, and core's live transcript off while it runs.
- Pick: **(b)**. Settings → Recording → "Live transcript": Whisper (the default), or
  Apple Speech in Hindi and English (`hi-IN`), English (India) or English (US).
  - `src-tauri/speech/margin-speech.swift` uses SpeechAnalyzer with SpeechTranscriber
    (macOS 26). `build.rs` compiles it, and Tauri bundles and signs it
    (`bundle.externalBin`). It reads float32 samples on stdin and writes final results as
    JSON lines.
  - `applespeech.rs` runs one helper for each source: the microphone and the call audio
    in a call, the microphone in person. It reads the growing WAV files and writes core's
    live transcript lines. The source gives "You" and "Them" exactly, in place of the
    loudness guess.
  - At Start, Margin checks that the locale is ready. If not, the live transcript uses
    Whisper and a message says so. Choosing a locale in Settings downloads its assets.
  - The final transcript does not change. It still uses the speech model.
- Cost: Margin maintains a Swift helper, and the build needs Xcode 26 or later, as
  minutes-core already does. The upstream route stays open: when core allows Apple Speech
  during a recording, Margin can drop the helper.

## The notepad view and meeting times

### D57. A direct way into the notepad view, and back
- New fact: the owner uses the notepad view (D51) every day, beside a call. The only way
  into it was to drag the window narrower by hand, and the only way back was to drag it
  wider again. The owner asked for a direct way.
- Options:
  - (a) A separate notepad window.
  - (b) A mode flag that changes the layout, apart from the width.
  - (c) The width stays the only switch. A command resizes the window, and leaving puts
    the window back where it was.
- Pick: **(c)**. The layout still follows the width (under 760 px is the notepad), so a
  resize by hand still works, and there is one state, not two.
  - Ways in and out: View → "Enter Notepad View" or "Leave Notepad View" (⌘⇧N), and a
    button right of the sidebar button in the title row. The menu bar item has "Open as
    Notepad". `notepad.rs`.
  - Entering keeps the window's top, bottom and right edge, at 480 px wide. Leaving
    restores the last wide frame. Margin also remembers the last notepad frame, so a
    notepad that you moved or resized comes back where you left it. A frame that no
    longer fits the screen is moved and shrunk onto it. The frames are kept for the run
    only, because the window opens wide at each launch.
  - AppKit animates the resize (`setFrame:display:animate:`).
  - The recording chip gets no new control. A click on it brings the window back in the
    view it had, and D53 keeps the chip to the time, Stop and Notes.
  - The traffic lights move down 6 pt (`trafficLightPosition` y 22 → 28). At 22 their
    centre was 20 pt from the top, and the title row's controls are centred at 26 pt in
    the 52 pt row. Now all of them share one centre line, in both views.

### D58. Start, Stop and ready times come from core's job record
- New fact: the owner asked to see the recording's start and Stop times, and when the
  notes were ready, as numbers in the app. Long waits after Stop are the problem the
  owner works on upstream, so the time from Stop to ready matters most.
- Options for the data:
  - (a) Add the times to the meeting file. That changes the meeting file format, which
    Obsidian, the minutes CLI and MCP read. Not without the owner's OK.
  - (b) Work out Stop as the date plus the duration. The duration is the audio's length,
    not the clock's, and there is no ready time in the file.
  - (c) Core's job record. Core writes `recording_started_at`, `recording_finished_at`
    and `finished_at` for each job, and keeps finished jobs in `<state>/jobs/archive/`.
    It does not prune that folder.
- Pick: **(c)**. `processing::times_for` finds the newest job whose `output_path` is the
  meeting file. It reads the active jobs, then the archive. The archive listing is kept
  until the folder changes, as in D32.
  - The header shows "Tue, 10 Nov • 11:31 AM – 12:24 PM • 53m 3s • people". Under it, a
    quiet line shows "Ready at 3:00 PM • 2h 36m after Stop".
  - "Ready" is the job's `finished_at`: the time core finished the transcript and the
    speakers, which is when the "Meeting ready" notification goes out. It is shown only
    for a job that produced a meeting. The summary comes later (D40) and is not in it.
  - The processing view shows "Stopped at 12:24 PM • 4m 12s ago". It counts each second.
  - A value that the record does not have is left out. An older meeting, a meeting from
    the minutes CLI, or a file renamed since it was written shows the date and the start
    time as before. A Stop before the start, or a ready time before Stop, shows nothing.
  - A recording inside one minute shows one time, not "10:37 AM – 10:37 AM".
  - One separator for the whole header: the `·` in the date and the `•` dot between
    parts were mixed. A dot that would start a line is clipped, so a wrap leaves no dot
    at the end of a line.

## Real recordings, 2026-11-10

### D59. An untitled meeting gets its title from the summary, in the frontmatter only
- New fact: the owner's 53-minute call had no title at Stop. It is titled "Akash", from
  the first words of the transcript. The worker runs with summaries off (D40), so core's
  title step had no summary text, logged `missing-summary-text`, and kept that fallback.
  The summary that Margin writes later never set a title.
- Options:
  - (a) Keep the fallback title.
  - (b) Turn summaries on in the worker. That brings back the wait that D40 removed.
  - (c) After the summary, ask the summary engine for a title, with core's public
    `summarize::refine_title`, and change the title in the frontmatter only.
  - (d) As (c), and rename the file with core's `markdown::rename_meeting`, as core does
    when it makes a title.
- Pick: **(c)**.
  - Only for a meeting that had no title at Stop. Stop leaves a marker,
    `drafts/<job>.untitled`. A title typed in the meeting view before the summary ends
    is kept.
  - The file keeps its name, as with a title typed in the meeting view (`set_title`).
    Links from Obsidian notes, the job record that gives the meeting's times (D58) and
    Ask's chat key keep working.
  - Margin checks the model's answer: one line, 2 to 12 words, at most 80 characters,
    and not a sentence about the task. Else the meeting keeps its title. Core's own check
    is private.
- Cost: one more call to the summary engine for each untitled meeting. The file name
  still has the fallback words.
- Upstream: core's resummarize could return the title that the summary call already
  writes (`Summary.title`), so no second call is needed.

### D60. Rolling pieces are done again when the title or the settings change
- New fact: on the owner's real call on 2026-11-10, a title typed after Start changed the
  decode hints. Core rejected the first microphone piece (114 s of audio) at Stop with
  "different transcription settings" and transcribed it again. That took 55 s of the wait
  after Stop. D47 knew about the rejection, but not its cost. Core v0.34 words this reason
  "different transcription settings or decode hints (title/context/calendar/vocabulary)".
- Related risk: rolling loads the config at Start, and the worker loads it again at Stop.
  A Settings change during a meeting made every piece fail the check.
- Options:
  - (a) Keep D47: core does the range again after Stop.
  - (b) Hold the title until Stop. The title also goes into the hints of every later
    piece, so this changes nothing.
  - (c) When the inputs change, do the finished pieces again from the stem file during
    the meeting, when the thread has no new piece to do.
- Pick: **(c)**. `rolling.rs` keeps the inputs of each piece: the transcription settings
  and the decode hints. Each loop reads the title, and the config file when its
  modification time changed. When the thread is idle, it does again the first piece
  whose inputs are not the current ones. New audio always comes first. A piece that fails
  the second time is dropped, and the final pass covers its range.
- A title typed in the last minute before Stop can still leave pieces that do not match.
  Stop waits for at most one piece (20 s), as before.
- Not measured on a real call yet. The log line "rolling transcription finished" now
  counts `redone`.

### D61. Margin for Windows ships on the Microsoft Store, as an MSIX named Margin Notes
- New fact: docs/brief.md put Windows out of scope for v1. The owner now has a Microsoft
  Store developer account and a Windows laptop for tests, and wants Margin on the Store.
- Where the code lives:
  - (a) A second repository for Windows.
  - (b) This repository. The UI and most of the Rust are shared, and the Windows parts
    sit behind `cfg` gates.
  - Pick: **(b)**. The work is on the `windows-port` branch until the Windows build
    records and transcribes a meeting. It then merges into `next-release` as one change.
- The package:
  - (a) An EXE installer from Tauri, linked from the Store. The publisher must sign it
    with a certificate from a trusted authority, host it, and update it. Microsoft's own
    signing service takes individual developers from the United States and Canada only.
  - (b) An MSIX. The Store signs it, hosts it and updates it, at no cost.
  - Pick: **(b)**. Tauri does not make an MSIX, so Microsoft's `winapp` CLI packs the
    built `margin.exe` with `windows/msix/AppxManifest.xml`.
- Costs of an MSIX:
  - It needs the restricted capability `runFullTrust`. Each submission gives the reason.
  - It cannot install WebView2. It uses the copy that Windows has.
  - The Store build must not update itself, so the updater (D38) is off in it.
- The name: "Margin" was taken in the Store. The product is **Margin Notes**. The package
  display name must be a reserved name, so the Start menu and the window say "Margin
  Notes" on Windows. The Mac app stays "Margin".
- The version: the Store does not take a version that starts with 0, and it keeps the
  fourth part. The package version is `(major + 1).minor.patch.0`, so Margin 0.0.10 is
  package 1.0.10.0 and Margin 1.0.0 is package 2.0.0.0. The order of versions stays the
  same for every release. About shows Margin's own version.
- Not known yet: how Windows records the other people on a call. Core's
  `core-audio-tap` backend is for macOS only. This gets its own decision.
- The identity values, the listing text and the answers for Partner Center are in
  docs/windows-store.md.

### D62. The first Windows build: where data goes, and what is off
- New fact: on 2026-11-13 Margin built and ran on Windows 11 (the owner's laptop, Visual
  Studio 2026, Rust 1.100). A 31 s recording from a test WAV became a meeting file 7 s
  after Stop, on the CPU. The Mac build passed its tests and all 88 end-to-end checks
  with the same code.
- macOS code stays as it was. Each Windows path sits beside it behind `cfg`. The Windows
  calls are in one module, `win.rs`.
- Data: Margin's settings, models and state go to `%LOCALAPPDATA%\Margin`. The roaming
  folder is wrong for them, because the models are large and a roaming profile copies
  its folder to each PC. In a Store package, Windows redirects this folder to the
  package's own store and removes it on uninstall.
- Meetings: the default folder is `Meetings` in the Documents folder that Windows gives.
  With OneDrive backup on, that folder is in OneDrive, so the audio syncs. Options: a
  local folder as the default, or the Documents default with a note. Pick: **keep the
  default, and say it**. Setup and Settings show a note when the chosen folder is in
  OneDrive, with a way to choose another folder. Documents is where a user looks for
  the files, and some users want the backup.
- Voices: minutes-core keeps `voices.db` in `%USERPROFILE%\.minutes`. It ignores `HOME`
  on Windows, so a sandbox does not isolate it. The end-to-end pass links that folder
  into its sandbox and stops when a real one exists (UPSTREAM-PATCHES.md #1).
- The global shortcut is Ctrl+Alt+Shift+R. Windows keeps the shortcuts with the Windows
  key for itself.
- Off on Windows, and hidden in the UI (**changed by D104:** Record call works):
  - Record call. Core's call capture is for macOS only. Upstream tracks capture with
    WASAPI loopback in silverstein/minutes issue 253. Margin offered to contribute it
    there on 2026-11-17.
  - The recording chip. It needs a window above full-screen apps on every desktop.
    Start does not hide the window on Windows (**changed by D119:** Windows has the chip).
  - The Apple Speech live transcript (D56). The live transcript is Whisper.
  - The updater (D38) and open at login (D16). The Store updates the app. Open at login
    needs a startup task in the package.
  - The call suggestion.
- The build: `ort-sys` rc.10 finds the output folder by counting folders above
  `OUT_DIR`, and cargo 1.100 changed that layout. Options: pin an older Rust for the
  whole repository, or prepare the folders in a script. Pick: **the script**,
  `scripts/build-windows.sh`. It leaves the Mac build and the `ort` pin alone. It also
  copies `DirectML.dll` and the four Visual C++ runtime DLLs beside `margin.exe`, because
  Windows does not include them.
- Not tested yet: a real microphone (the laptop had none active), a release build, a PC
  that never had the build tools, Ask and summaries, and the tray by hand.

### D63. The Windows build uses the graphics card, and needs Windows 11
- New fact: on 2026-11-13 the release build was timed on the owner's laptop (Ryzen 7
  6800H, RTX 3070 Ti Laptop GPU). Transcription of 231 s of English speech:

  | Model | CPU | Vulkan |
  |---|---|---|
  | `base` | 14.3 s | 4.5 to 5.4 s |
  | `small` | 45.0 s | 7.5 to 8.6 s |
  | `large-v3-turbo` | 219.7 s | 10.9 to 11.3 s |

  The integrated Radeon GPU was also about 4 times faster than the CPU with
  `large-v3-turbo`. Speaker separation adds about 17 s, on the CPU in each build.
- Options: CPU only, Vulkan, or CUDA. CUDA is for NVIDIA cards only and needs its
  runtime on the PC. Upstream prefers Vulkan on Windows.
- Pick: **Vulkan, by default**. `large-v3-turbo` on the CPU runs at the speed of the
  recording. The owner's Hindi-English meetings need that model.
- One package serves each PC. With no usable Vulkan device, whisper.cpp logs "no GPU
  found" and uses the CPU. This was tested with the drivers turned off.
- The package ships the Vulkan loader, `vulkan-1.dll`, beside `margin.exe`. The exe
  imports it, and only a graphics driver installs it. Without it, the app does not start
  on a PC with no such driver.
- Cost: the package is 44 MB, not 28 MB. The build PC needs the Vulkan SDK.
- CPU: the build sets `GGML_NATIVE=OFF`, so whisper.cpp uses AVX2 on each build PC. A CPU
  with no AVX2 cannot run Margin Notes. Those are older than about 2013.
- Windows: the minimum is Windows 11. An MSIX cannot install WebView2. Windows 11
  includes it, and Windows 10 does not always have it.
- The release build of whisper.cpp had no optimization at first, and took 194 s for 46 s
  of audio. `scripts/build-windows.sh` sets the compiler flags back
  (UPSTREAM-PATCHES.md #21).
- A real microphone works. The laptop's Windows build shows its own microphone prompt for
  Margin Notes at the first recording.
- The loader is version 1.4.363.0, from the Vulkan runtime files of LunarG. Its license
  is Apache 2.0 and MIT, and the license file ships with it.
- "Use the graphics card" in Settings → Transcription turns the GPU off, for a PC with a
  bad driver. minutes-core has no setting for this (UPSTREAM-PATCHES.md #23). So Margin
  sets `VK_LOADER_DRIVERS_DISABLE=*` for itself at start, and the Vulkan loader then
  finds no device. A change applies at the next start.
- The package as an installed app, tested on 2026-11-17 with Developer Mode:
  - Windows shows a package no microphone before the user answers its prompt. Margin
    asks for that prompt at the first Record and from the Allow button.
  - Settings and models go to the store of the package, and removal deletes them. The
    meetings folder and `%USERPROFILE%\.minutes` stay.
  - The app writes nothing into its install folder.
  - To register the package folder again reset the microphone answer. Not known: if an
    update from the Store does the same.
- A real meeting, 2026-11-17: 15 minutes of one of the owner's calls, two people, mostly
  English with short parts in another language.

  | Run | Total | Transcription | Words |
  |---|---|---|---|
  | `small`, GPU | 252 s | 209 s | 1123 |
  | `large-v3-turbo`, GPU | 129 s | 83 s | 2116 |
  | `large-v3-turbo`, CPU | 2252 s | 2214 s | 2052 |
  | `large-v3-turbo`, GPU, language Hindi | 281 s | 244 s | 309 |

  - On the CPU, `large-v3-turbo` took 37 minutes for 15 minutes of audio. On the GPU it
    is about 11 times faster than the recording, and it used about 2.5 GB of GPU memory.
  - `small` was slower than `large-v3-turbo` on the GPU, and wrote half the words.
  - `large-v3-turbo` wrote English for each line, also where the speech was not English.
    Some of those lines are a guess. The Mac transcript of the same 15 minutes is the
    same: English only, 1815 words. So this is Whisper, not the Windows build. `small`
    wrote those parts in scripts that nobody can read. Language set to Hindi lost the
    English.
  - Speaker separation found three speakers and a large unknown group for two people,
    from the mixed file. A call on the Mac has one file for each side. Windows gets that
    with call capture (D62).
- Not measured: a meeting that is mostly Hindi, the live transcript on the GPU, a second
  PC, and a PC with no `vulkan-1.dll` in Windows.

## Upstream updates

### D64. A workflow of Margin's own opens the pull request for a new minutes-core
- Number: D61 to D63 are in use on the `windows-port` branch. This entry takes D64, so
  the two branches merge without two entries with one number.
- Need: upstream `silverstein/minutes` tags releases often. Each bump was a local build,
  a test run and the end-to-end pass, done by hand. Upstream cannot notify Margin, so
  Margin must ask.
- Options:
  - (a) Dependabot. dependabot-core can move a cargo git dependency that is pinned to a
    tag that looks like a version. It cannot do this bump:
    - It updates the lock with `cargo update -p minutes-core`. That resolves
      minutes-core's crates fresh. The bump must seed `Cargo.lock` from upstream's lock
      (D48), else `ort` and `pyannote-rs` move to releases that break the build.
    - It does not move a pin by `rev`, the pin that D48 uses now.
    - It does not change the label in `src-tauri/src/commands.rs` or the `# Now:` line.
    - It runs no build or test on macOS, and `ci.yml` does not build the Rust side.
    - `.github/dependabot.yml` turns off cargo version updates on purpose.
  - (b) Renovate. A custom manager can find the tag. The hosted Renovate app does not
    run commands after the update, so it cannot seed the lock or run
    `scripts/bump-upstream.sh`. A self-hosted Renovate can, but it is a second system to
    run and to trust.
  - (c) A GitHub Actions workflow in this repository that runs
    `scripts/bump-upstream.sh`.
  - (d) Keep the bump by hand.
- Pick: **(c)**, `.github/workflows/upstream-bump.yml`. It uses the script, so a bump in
  CI and a bump at a Mac are the same edit. It runs each Monday, and by hand with an
  optional tag or commit SHA.
  - The script gets `--no-build`. Without the flag it works as before.
  - Three jobs. `plan` and `check` have a read-only token. `check` compiles upstream code
    on `macos-26` with no credentials on disk, and sends the change as a patch artifact
    before the build starts. `pr` can write. It runs no upstream code, and it refuses a
    patch that changes a file other than `Cargo.toml`, `Cargo.lock` and `commands.rs`.
  - The checks run in the workflow: the UI type check and build, `cargo test`, and the
    end-to-end pass. A failed check makes the pull request a draft.
  - No cache is saved. A cache that upstream code wrote could reach the release build,
    which has the signing keys.
- Limits:
  - The workflow token opens the pull request, so `ci.yml` waits for a person to select
    "Approve workflows to run". A GitHub App token or a personal access token in a secret
    would start it at once. That is a new secret, so it is left to the owner.
  - The runner has no microphone, no system audio and no Apple Speech. A real call on a
    Mac stays a manual step.
  - It is not known yet that the end-to-end pass works on a GitHub runner (speech models
    on a virtual Mac, the macOS voices that the fixtures use). Its result shows in the
    pull request. When it does not pass, the checklist asks for a run on a Mac.

### D65. A normal installer for Windows, for tests outside the Store
- New fact: on 2026-11-17 the owner put the Store submission on hold, and asked for a way
  to install Margin Notes as a normal user does.
- `scripts/build-windows.sh --installer` makes `MarginNotes-setup-<version>.exe` with
  Tauri's NSIS bundle. It holds the same exe and DLLs as the Store package.
- It installs for one user, into `%LOCALAPPDATA%\Margin Notes`, with no administrator
  rights. It has no updater.
- It is not signed, so Windows SmartScreen warns. A certificate is a later decision, and
  only if this installer becomes a way to ship. Today it is for tests.
- WebView2: the installer downloads Microsoft's bootstrapper only when WebView2 is
  missing. Windows 11 includes it.
- The uninstaller removes the app. It leaves the settings and models in
  `%LOCALAPPDATA%\Margin`, the meetings folder and `%USERPROFILE%\.minutes`. A Store
  package differs: Windows removes its settings and models (D63).

### D66. The Windows copy from the installer updates itself, and the release builds it
- New fact: D61 left Windows updates to the Store. The installer of D65 installs a copy
  that the Store does not know, so that copy never got an update.
- Options: no update outside the Store, a second exe with the updater built in, or one
  exe that decides at start.
- Pick: **one exe that decides at start**. The updater is on when the process has no
  package identity, the exe is the one that the NSIS bundle made, and `uninstall.exe` is
  beside it. So the Store package and a build folder keep it off, with no build flag.
- The update is the setup exe, signed with the same updater key as the Mac update. The
  app reads the same `latest.json`. Its Windows entry has the key `windows-x86_64`.
- The setup runs with no questions and no administrator prompt. "Restart to update"
  starts the new version. Quit installs and does not start it. Nothing installs during a
  recording.
- Tested on 2026-11-17 with a throwaway key: 0.0.11 to 0.0.12, settings, model and a
  meeting kept byte for byte, and a wrong signature refused.
- The release: `release.yml` got two jobs, `windows-build` and `windows-publish`. They
  add the Windows files to the draft that the macOS job makes. A failed Windows build
  leaves the macOS release as it is. `ci.yml` builds the installer on the release pull
  request. The owner asked for this change to the release workflow.
- Cost: a release with no Windows entry in `latest.json` shows an error in Settings →
  Updates on Windows. Check the draft before you publish.
- The installer has no code signing certificate. SmartScreen warns at the first install,
  not at an update.
- Not tested: an update from GitHub over HTTPS, and the Windows jobs on a runner.

### D104. Record call on Windows, on a pinned copy of minutes-core with two changes
- New fact: on 2026-12-24 the owner put call recording on Windows in release 0.0.13, and
  approved that Margin does not wait for upstream. Core v0.34.2 cannot record what a PC
  plays (upstream issue 253).
- New fact: core deletes every line in Hindi script when 70 % or more of the lines are in
  Latin script. A call in Hindi and English lost its Hindi with no sign of it.
- Where core comes from:
  - (a) Wait until upstream has both changes.
  - (b) Copy core into this repository.
  - (c) Pin a commit of `askysh/minutes` that is `v0.34.2` plus the two changes.
  - Pick: **(c)**. This is an exception to "Margin keeps no fork" (D48), for these two
    changes only: the Windows call capture and the fix for Hindi lines
    (UPSTREAM-PATCHES.md #26 and #27). Both go to upstream. The pin goes back to
    `silverstein/minutes` when upstream has both.
  - Cost: `scripts/bump-upstream.sh` and the weekly workflow (D64) move the pin to
    upstream, and a ref without the two changes takes both away. The pull request of the
    workflow says that the new ref does not contain the old pin. Check for the two changes
    before you merge it.
- **More changes in the pin (2026-12-25).** New fact: in a real call a headset went off, and
  core did not open the microphone again. The rest of the meeting had no sound (D117). An
  in-person recording ended. This is in core, and Margin cannot work around it. The pin is now
  `16cbb465`, the branch `margin/v0.34.2-patches` of `askysh/minutes`. It has the two changes
  and these, for both systems:
  - A microphone or a call side that goes away does not end or empty a recording. Core
    records another device, or silence, until the wanted one works. It also holds in person
    (UPSTREAM-PATCHES.md #37).
  - Core writes to its log when a side goes, when it is back, and which part is missing
    (UPSTREAM-PATCHES.md #29).
  - The two sides of a call stay in step when the call side starts late, as it does on
    macOS when nothing plays.
  - The recording loop does not look for a call app on each pass. It started a process 10 to
    20 times per second (UPSTREAM-PATCHES.md #38).
  - **Changed by D141:** *Stop after silence* counts also while a microphone or the call side
    is away. In this pin it did not count then, and only the limit of 8 hours ended the
    recording.
  - The pin goes back to `silverstein/minutes` when upstream has all of them.
- **Changes to the text in the pin (2026-12-25).** New fact: two real calls, one on Windows and
  one on a Mac, had their full sound and still a bad transcript. The faults are in core, on both
  systems, and Margin cannot work around them. The pin is now `3829e038`, on the same branch,
  with these changes (UPSTREAM-PATCHES.md #39 to #43):
  - A sentence no longer stands twice after core decodes a short part again.
  - Speech that Whisper jumps over is decoded again. On one track, Balanced went from 355 to
    427 words. A retry wins only when it adds words and Whisper is sure of them.
  - Without headphones, the microphone hears the other person. Such a line goes away only when
    its sound is a copy of the call side at one steady delay. A line that the user said must
    stay, so the rule leaves some echo lines. Known limit: a short word of the user at the same
    moment, and as loud as the echo, can go away with it.
  - The live text cuts a word that repeats without end.
  - A noise such as "(phone ringing)" is not a title and not a project.
  - Not solved: Balanced takes long for Hindi. About 90 % of its work there is text that loops
    and that Whisper starts again. No safe limit was found. The answer is another model (D137).
  - The limits come from these two calls and from test audio.
- **Fixes for lost devices in the pin (2026-12-26).** New fact: a review of the recovery of
  devices found faults that Margin cannot work around. The pin is now `d5d083ef` of
  `askysh/minutes`, which is `3829e038` plus 21 commits (UPSTREAM-PATCHES.md #44 to #50):
  - *Stop after silence* counts also while a side is away (D141). Both systems.
  - Only a real microphone stands in for a lost one, and never a virtual cable. A headset with
    "Virtual" in its name can stand in. Both systems.
  - On Windows, the call side stays at its place after a gap, after a late output and after a
    pause, and no speech is cut for it.
  - On Windows, the microphone is at its place after a sleep and after a slow start. The last
    words of a microphone that stalls are kept.
  - On Windows, an output that needs two to four seconds to open is recorded. `minutes stop` also
    works while the recording waits for its microphone. The Stop of Margin always did.
  - Core asks less often which devices there are. A move to a better microphone can take up to
    1.5 s longer, and the old one still records in that time.
  - Not solved: the small errors of time that docs/open-risks.md lists. No commit was tried
    with a real device.
- How a call is recorded: WASAPI loopback, the sound that the PC plays. It needs no driver
  and no permission. It follows the default output of Windows, and the output for calls
  when that is another one. The microphone and the call go to two files, as on macOS.
- Loopback records all sound of the PC, not only the call. A video in another window is in
  the recording too. The process tap on macOS does the same.
- Loudness: on many devices loopback records after the volume control, and a muted PC gives
  plain silence. Margin compared the two stems on one scale. At a low volume that gave
  "You" for the words of the other side, and a false warning.
  - You / Them on a live line (`loudness.rs`): Windows compares each stem with its own loud
    seconds of the last two minutes. When both stems have sound and Margin does not know
    their levels yet, the line gets no name. macOS keeps its rule.
  - The warning that the other side is silent (D99): on Windows each real signal counts as
    sound, down to -80 dBFS. Loopback has no noise of its own, so only silence raises the
    warning. It still needs a minute, with 15 seconds of your speech in it.
  - A person who only listens gets no warning from D99, as it needs your speech. So on
    Windows the live view also says when the call side is exact zeros for 2 minutes. That is
    a line in the window and no notification, because people can wait or be muted. A call
    that is only quiet is never exact zeros.
  - The text on Windows names the two causes that give silence with no error: the PC is
    muted, or the call plays on another output than Windows.
- New fact: a real recording on Windows never had rolling transcription, live names on the
  lines or the checks of D68 and D99. Core locks each audio file while it records, and
  Windows then refuses every other read (error 33), also for an in-person recording. The
  tests did not see it, because a simulated recording has no lock. Margin now reads through
  a mapped view (`growing.rs`), which Windows documents as free of such locks. The better
  fix is in core (UPSTREAM-PATCHES.md #28), and it is not one of the two approved changes.
- New fact: core locks a meeting file too, for a moment, while it writes it. A list that was
  read then lost the meeting until the next start of Margin. Margin now tries again for up
  to a second, and it never keeps a failed read in the list.
- When a recording stops on its own, the window now gives the reason of core, as the
  notification does already.
- Suggest recording when a call starts stays off on Windows, and Settings does not show the
  switch (**changed by D119:** it is on, by the third way below). Three ways were looked at:
  - A list of processes. Zoom and Teams stay open all day, so it says nothing about a call.
    Core's own check runs `ps`, which Windows does not have.
  - The record that Windows keeps of which app used the microphone, in the registry. On the
    owner's PC (Windows 11 build 26300) it had no entry after 18 October for a desktop app,
    and desktop apps used the microphone after that.
  - The audio sessions of the microphone, which name the process that records. Not tried.
    This is the way to look at next.
- Core keeps a recording through a long silence while a call app is open. It finds no call
  app on Windows. So *Stop after silence* counts in a call there, and Settings says so
  (**changed by D119**, which also found that core does not keep it on macOS).
- The end-to-end pass runs on Windows, against the Windows page, and
  `.github/workflows/windows-e2e.yml` runs it on each pull request. A runner has no real
  `%USERPROFILE%\.minutes`, so the pass can link that folder into its sandbox there (D62).
- Not measured: a real call in Teams, Zoom or a browser, and the You / Them guess on real
  speech.

Decisions D67 to D94 belong to pull request #25. Release 0.0.12 ports some of its features
by hand, and keeps their numbers: D67, D68, D73, D74, D76, D77, D78, D79, D93 and D94. They
come after D102, in their own section. The other numbers stay reserved for pull request #25.

### D95. Rolling transcription keeps going when it is behind
- **Changed by D102:** the window of each source is at most 600 s, not 1.5 pieces, and one
  `SpanTranscriber` keeps the model loaded for the whole meeting.
- New fact against D47: D47 says the thread must stop when it is 8 minutes behind, to
  protect the capture. The thread only reads the capture files. A thread that is behind
  does not put the capture at more risk than a thread that keeps up. It can also keep its
  backlog on disk, so it does not need memory for it.
- New fact against D52: D52 says Best keeps up, with 298 s of compute for 660 s. That was
  11 minutes of one call, replayed, on a debug build, with the Whisper `small` live
  transcript. Issue #27 has the numbers from real use (Margin 0.0.11, MacBook Air M4):
  - The thread gave up in 7 of 9 calls of 30 minutes or more.
  - One second of stem audio cost 0.54 to 0.93 s of compute. The thread keeps up only
    below 0.5.
  - An idle Mac on AC power needed 442 s of compute for 480 s of one call.
- Options:
  - (a) Keep D47: stop for the rest of the meeting at 4 pieces of backlog.
  - (b) Never stop for being behind. Make pieces, oldest first, until Stop.
  - (c) As (b), and also use a lighter model for rolling. Not measured, and core takes a
    piece only when its settings match the final pass. The model is one of the settings.
- Pick: **(b)**.
  - Each source keeps one window in memory, at most 1.5 pieces (what `piece_cut::cut`
    reads). The rest of the backlog stays in the stem file.
  - The next piece is the oldest one by start sample, across the sources and the pieces
    that must be done again (D60). Then the pieces done are the earliest audio with no
    gap, and what is left for the final pass is the newest audio.
  - The thread stops early only for a real failure, and records the reason: the model
    file is gone, a piece panics, or 3 pieces fail in a row.
  - It keeps the utility priority, and Stop still waits at most 20 s for the piece in
    progress. It never touches the capture.
  - The progress has `behind_secs` and `recorded_secs`, and the `rolling` event now also
    comes from an idle thread (at most every 30 s, when a value changed). The recorder
    view has the progress. The live view says when the thread is more than 4 minutes
    behind or has stopped, and the chip's tooltip says the same (`src/facts.ts`).
- Not measured yet: the effect of this change on the wait after Stop in a real call. A
  thread that is behind at Stop leaves the same work as before, and a thread that keeps
  making pieces leaves less. How much less depends on the Mac. Measure on a real call, on
  battery, with the Apple Speech live transcript on.
- Cost: a thread that is always behind uses the GPU for the whole meeting, and the heat and
  the battery go with it. No one measured that on a real call (D47 asks for it still).

### D96. The decode hints from the first piece hold for the whole meeting
- New fact against D60: issue #29. On 2026-11-25 (a 74-minute call) the title was typed
  at minute 31. Core rejected 27 of 47 pieces at Stop, and the wait was 67 minutes. D60
  does a stale piece again only when the thread has no new piece to make, so it did 3.
  The same 8 minutes of a real call, processed twice: 429 s of Whisper time without a
  title and 491 s with it, and 826 and 823 words. A title in the prompt cost up to 14%
  more time and gave about the same words. Part of the 14% can be heat.
- New fact against phase 1 of D96: phase 1 fixed the hints and the job title at Start.
  The owner types the title in the first minute or two after Start, so the title at Start
  is usually empty. The first piece starts only after about `PIECE_SECS` (120 s) of audio
  plus the cut. So with phase 1, most meeting files got a name from the first words of
  the transcript again. The title is known well before the first piece, so fixing the
  hints at the first piece keeps the file name and costs nothing in stale pieces.
- Options (from the issue):
  - (a) Use one set of hints for the whole meeting, in rolling and in the final pass.
  - (b) Keep the hints, and make core accept a span whose hints are a subset of the final
    hints. This needs a change in core.
  - (c) Keep D60, and give the stale pieces a share of the thread's time when it is behind.
    This costs compute that the thread does not have.
  - For (a), the moment that fixes the hints: Start (phase 1), or the start of the first
    piece. The first piece is the pick, for the reason above.
- Pick: **(a)**, with the hints fixed when the first piece starts.
  - `rolling::start` takes the title at Start. The recorder gives the session each new
    title (`Session::set_title`), and Stop gives it the title from the UI. When the worker
    starts its first piece, it fixes the title and makes the decode hints from it. A title
    typed or changed after that never changes the hints, and never changes the settings
    fingerprint.
  - `Session::finish` reports the fixed title (`Finished::hints_title`). Core makes the
    hints of the final pass from the job's title. So when the checkpoint has pieces, the
    recorder queues the job with the fixed title. A piece that was in progress at Stop
    and finished inside the 20 s wait is in the checkpoint, so the fixed title holds. A
    piece that runs longer is dropped, and then it is as if no piece existed.
  - When rolling transcription is off, has no model, or hands over no pieces, no hints are
    at stake. The job is queued with the title at Stop, as before phase 1. There is no
    marker file.
  - A title typed or changed after the first piece started, and that is different at Stop,
    is kept as `drafts/<job>.title`. The sidebar, the processing view, the meeting view
    (`read_meeting`), the meeting list (`list_meetings`) and "Meeting ready" show the typed
    title while the marker exists. When the meeting is ready (Complete or NeedsReview),
    `finish` puts the title in the frontmatter, as D59 does, and removes the marker. A
    failed job keeps the marker, so a retry applies it. If the file cannot be changed, the
    marker stays and the next poll tries again.
  - The typed title wins over the summary's title (D59). The meeting is not marked
    untitled.
  - A Settings change during the meeting still makes pieces stale, as D60 says. The hints
    are made again then, from the fixed title and the new config.
- Costs:
  - A title typed after the first piece started does not name the file. The file name
    comes from the title at that moment, or from core's fallback title (the first words of
    the transcript) when there was none. The title in the frontmatter is the typed one.
  - A title that is cleared after the first piece started does not clear the meeting's
    title: the fixed title stays.
  - A tool that looks for the meeting file by its name (the e2e pass did) must use the
    job's `output_path`, or the title in the frontmatter, in its place.
  - The hints of the final pass have no words of a title that is typed after the first
    piece started. The measured effect on the words was nil (826 against 823), so this is
    not expected to matter.
- Other inputs of core's settings fingerprint (`settings_fingerprint` and
  `build_decode_hints`, checked in the pinned core, 209265f):
  - The transcription settings (`config.transcription`) and the engine: they change when
    the user saves Settings during the meeting. The thread reads the config file's
    modification time every loop and does the pieces again (D60). Unchanged.
  - The identity name and aliases: core adds them to the hints only when
    `user_is_participant` is true, and that needs an attendee. Margin passes no attendees,
    because it turns the calendar off (D9). So the identity is never in the hints.
  - A calendar match at the final pass: core looks up an event with the calendar
    integration, and Margin sets `calendar.enabled = false`. So no event is found, and the
    calendar title and the attendees are never in the hints.
  - The vocabulary store (`vocabulary.toml`): it is in the hints, and the user can change
    it in Settings during the meeting. Changed with this decision: the thread now watches
    the vocabulary file's modification time too, and makes the hints again when it
    changes, as for the config file. A change in the last minute before Stop can still
    leave pieces that do not match, as for D60.
  - The minutes CLI or MCP can change the config or the vocabulary of Margin's folders
    during a meeting. They have the same effect as Settings.
  - The core version is part of the fingerprint. It cannot change during a meeting.

### D97. The worker keeps the Mac awake while it transcribes
- New fact: issue #28. After Stop, nothing told macOS that the worker was busy. On Margin
  0.0.11 the Mac slept for 25 of 69 minutes, 4 of 57 and 63 of 106 during three jobs, and
  the worker made progress only in the short wakes that macOS makes by itself.
- Options:
  - (a) Do nothing and tell the user to keep the Mac awake.
  - (b) An IOKit assertion of type `PreventUserIdleSystemSleep`, held by the worker.
  - (c) `ProcessInfo.beginActivity` with `.idleSystemSleepDisabled`.
  - (d) A `caffeinate -i -w <pid>` child process.
- Pick: (b). `power.rs` makes the assertion with three IOKit calls that Margin declares
  itself, so no new crate is needed. It holds the assertion while
  `jobs::process_pending_jobs` runs, and the worker exits when the queue is empty. Windows
  uses `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)` on the same thread.
  The code for Windows is not compiled or run on the Mac that wrote it.
- Why (b):
  - (a) leaves the bug.
  - (c) goes through Objective-C and needs an activity token object that must stay alive.
    It does the same thing as (b), with more bridging code.
  - (d) starts a second process that can outlive the worker or die before it. The assertion
    name in `pmset -g assertions` then shows `caffeinate`, not Margin.
  - (b) shows in `pmset -g assertions` and in Activity Monitor with the name "Margin is
    transcribing a meeting". It does not keep the display on.
- A closed lid still sleeps the Mac. So do a low battery, the Apple menu and a thermal
  emergency (Apple's header `IOPMLib.h` and Technical Q&A QA1340 say so). The assertion
  helps when the lid is open and the user walks away. It does not help when the user closes
  the lid.
- What the app says: while a meeting transcribes, the processing view says "Margin keeps
  your Mac awake until this is done. Closing the lid pauses it." With the facts of D98, it
  also says how much audio was left at Stop and how long the Mac slept. It gives no
  estimate of the time left ("About N minutes"), which issue #28 asked for: the speed of
  one Whisper call changes about threefold with heat (issue #27), and the worker also
  separates speakers after the words, so Margin has no honest number.
- Checked on 2026-11-29 on this Mac: `pmset -g assertions` listed `PreventUserIdleSystemSleep`
  with the name while the guard lived, and did not after it was dropped. After `kill -9` of
  the process, it did not list it either. No document that I found says the second part,
  so it is one observation. A real worker on a real job, and a real sleep, are not tested.

### D98. A record of facts for each job
- New fact: issue #30. To find why the transcripts of 19 to 29 November were slow, a reader
  had to parse 50,000 log lines, the macOS power log and the job archive. Core's job record
  has `started_at` and `finished_at` only.
- Options: (a) ask core to keep more in its record. (b) Parse the logs when needed. (c) Keep a
  record of Margin's own.
- Pick: (c). `jobfacts.rs` keeps one JSON file for each job in `state/job-facts/`, with mode
  0600, written with `write_atomic`. Core needs no change.
- What is in it:
  - Margin's version, the core commit, the model and the engine, and the kind (call or in
    person).
  - The start and stop times, and seconds of audio for each source at Stop (the recording,
    and for a call the voice and system stems).
  - The power source and the thermal state at Start and at Stop. macOS gives both. Windows
    gives `None`.
  - What rolling transcription did: on or off, pieces, failed, redone, compute seconds,
    behind and recorded seconds at Stop, why it stopped, and the seconds that the pieces
    cover for each source.
  - For each attempt (a retry is a new one): each stage that core reports, with its start,
    end, wall seconds and seconds asleep. Also the outcome, and a fixed name for the kind of
    core's error, such as `transcribe.model_not_found`. It is never text from the error: an
    allowlist (`ERROR_KINDS`) maps the fixed start of each core error format to a name, and
    any other text is `other`. A title can look like any word, so a list of things to refuse
    is not safe. A test builds the real core errors and fails if core changes a text. Also how many pieces core was offered, took and refused,
    and the refusals by reason. The worker counts the last two from two core log events with
    a tracing layer.
- What is never in it: a meeting title, a name of a person, transcript text, a file path or
  a file name. A test checks this with a job that has a title and paths. "Copy diagnostics"
  uses the same facts, so it has none of these either.
- Who writes it, and when: both may write. Stop queues the job first and writes the Stop
  facts after, so a worker that is busy with an earlier job can pick up the job in between.
  Each write reads the file, merges and writes it, under an exclusive file lock
  (`state/job-facts/.lock`) that both processes take. The app keeps the attempts that are in
  the file. The worker keeps its own attempts and takes the Stop facts from the file when it
  has them (`recording.stopped_at` is set). A lock that fails is logged, and the write goes
  ahead, because facts must never stop a job.
- Seconds asleep are measured on macOS only. Rust's `Instant` there reads `CLOCK_UPTIME_RAW`,
  which does not count sleep (the standard library of Rust 1.99.1 says so). A thread in the
  worker compares it with the wall clock every 5 s, and counts a gap of more than 2 s as
  sleep. Windows has no such clock in Rust's standard library, so the record says `null`
  there and not zero.
- Keep time: the files stay until Reset. Reset removes everything in `state/` except the
  models, so it removes the facts too. Core never prunes its job archive, and Margin does
  not prune the facts. Moving a meeting to the Trash does not remove them. They hold no
  title, so that leaves nothing about the meeting.
- Reads: `job_facts(job_id)`, `meeting_facts(path)` (the newest job that wrote the file) and
  `diagnostics_text(job_id)`. The UI gets `audio_left_at_stop` for each source and
  `asleep_secs` with the facts. The estimate of the wait and the processing view text are
  not part of this decision.
- Costs: a failed write is logged and never stops a job. An older job has no facts, and the
  calls return `None` for it. The facts keep the engine that the config asks for. Core can
  use another engine when the one asked for is not available, and the facts do not show that.

### D99. Margin checks the audio files while a recording runs
- New fact: the review of 29 November 2026 (findings REC-1, REC-2, REC-3, UI-3). In a call,
  the tap can deliver only zeros for a minute or more, and core's mixer can stop writing
  all three files while one source delivers nothing. The meter shows only the mixed level,
  so it looks alive. The owner learned of it after processing, or never. Core has a
  detector for the first problem (`remote_silence::RemoteSilenceDetector`), and its
  dual-source path, which Margin uses, does not run it.
- Options:
  - (a) Do nothing until upstream runs the detector in its capture loop.
  - (b) Margin feeds core's detector from the stem files, and adds a check for files that
    do not grow.
  - (c) Margin writes its own detector.
- Pick: (b). `capturewatch.rs` is a small struct. The recorder's ticker calls it once each
  second with the file sizes and the level of the last second of each stem. The level is
  `min(100, rms * 2000)`, the scale of core's native helper. Core's thresholds stay: the
  other side is silent for 60 s when it was never heard, or 120 s after it was heard, with
  at least 15 s of speech on the microphone in that time. Nothing in the code gave a reason
  to change them.
- A stem that did not grow since the last tick gives no sample. The detector does not count
  that time, so a stalled file never counts as silence.
- The stall rule: when no file (the recording, and for a call both stems) grew for 15 s,
  Margin says that it receives no audio. Before the first growth of any file, it waits for
  30 s after Start, as a permission prompt or a Bluetooth microphone that connects can
  delay the first audio. When two ticks are more than 5 s apart (the process was
  suspended, or the Mac slept), the stall clock starts again and that tick gives no alert
  and no sample to core's detector. A stall clears when a file grows again. A second
  notification for a stall waits 5 minutes after the first. The window text shows at once.
- The stall sentence for a call asks for a check of the microphone and the sound of the
  call. The sentence for an in-person recording asks for a check of the microphone only.
- What the person sees: `RecorderView.capture_alert` holds one sentence, and the UI shows it
  as it is in the chip and the live view. A system notification goes out when a stall
  starts, and when the other side was never heard since Start. A stall comes before the
  silence of the other side, as it explains it.
  - The reviewer's decision of 2026-11-29: when the other side was heard before and then
    is silent for 120 s while the microphone has speech, the alert shows in the chip and
    the live view only. No system notification goes out. A person who presents for two
    minutes to a muted audience is in a normal call, and a notification there teaches
    people to ignore the alert.
- The text is true in every case. It says "has not heard", and "if they are speaking". The
  detector cannot know that anyone speaks. A false alarm can come from:
  - the other people are muted, and you present for 2 minutes (or for 1 minute, when they
    never spoke yet).
  - you wait alone in a call, and talk to yourself for 15 s in one minute.
  - the call plays on another device, a phone or a headset that the Mac does not route.
  In each case the sentence is still correct, and it asks nothing of the person except to
  look. The alert clears by itself after 5 s of call audio.
- A recording that ends by itself (the capture thread returned, and no one asked for Stop)
  sends a system notification with the reason, and brings the main window forward. The
  toast in the window stays. The reason is the error of the capture thread, when it had one.
- On a finished meeting, `MeetingDetail.capture_notice` has one or two sentences, made in
  `capturenotice.rs` from the `recording_health` frontmatter: the state of the remote audio,
  then each warning by kind and source, then the stem ratios. Margin does not show core's
  own message text, which names "Minutes". A code that core adds for its own use gives no
  notice.
- Costs and what is not done:
  - The check reads two files each second. It reads 32 KB at most from each.
  - The check cannot tell a muted remote side from a broken tap. Only the person can.
  - The stall rule shows the problem. It does not repair it. The repair is in core (a mixer
    that aligns the sources by time). That is the patch for REC-4 and it is not part of
    Margin.
  - Not run on a real call. The test drives the struct with a fake clock and injected sizes
    and levels.

### D100. A failed job stays visible, and the log files are private and bounded
- New fact: finding UI-1 and issue 30. A failed job showed only while the person looked at
  it. `margin.log` holds paths, and a path holds a title. It grew to 5.3 MB in three weeks,
  with the default mode of the umask.
- Pick for the job: `JobView.dismissed` is true when core's job has `notice_dismissed_at`.
  The command `dismiss_job(id)` calls core's `dismiss_job_notice`. The job stays, with its
  audio, and a retry still works. The failure notification carries the job id, and a click
  on it brings the window and sends `open-job` with the id.
- Pick for the logs: at the start of the app (not the worker, not `--dev`), `margin.log` is
  renamed to `margin.log.1` when it is larger than 5 MB. The older files move up, and 3 old
  files stay. Nothing rotates the log while the app runs, so it can grow past 5 MB in a long
  run. The file has mode 0600, an older file is changed to 0600, every rotated file is
  changed to 0600 (a rename keeps the old mode), and so is `margin-worker.log`.
- Log lines name a job by its id. They do not log a meeting path, because the path holds the
  title. A worker that started before the rename keeps its handle and writes
  to `margin.log.1` until it ends.
- `margin-worker.log` is empty because the worker's tracing goes to `margin.log`, and the
  worker prints nothing else. It stays for native crash output, which only stderr gets. The
  worker now logs one line when it ends, with its exit code and the number of jobs it ran. A
  worker with no such line was killed or crashed. A panic hook logs the panic through
  tracing, then runs the default hook.
- Not done: the two INFO lines for each Whisper chunk come from core
  (`minutes_core::transcribe`, "starting whisper transcription" and "transcription
  complete"). A directive for that target would also hide the model load, the chunk plan and
  the decode lines of the same module, and a filter cannot choose by message text. Margin
  leaves them.

### D101. Margin says when the meetings folder is in iCloud Drive
- New fact: finding FIELD-1. On the owner's Mac, "Desktop & Documents Folders" is on, so
  the default folder `~/Documents/Meetings` syncs to iCloud. The README and PRIVACY.md said
  that audio stays on the Mac. Windows already shows a note for OneDrive (D61, D62). macOS
  showed nothing.
- Pick: **say it, and do not move anything.** One backend command, `folder_sync_service`,
  replaces `folder_in_onedrive`. It returns `onedrive`, `icloud` or nothing. One component,
  `SyncNote`, shows the note in Setup and in Settings. The default folder stays in
  Documents, for the reason in D62.
- How macOS finds iCloud:
  - By path: a folder in `~/Library/Mobile Documents` (iCloud Drive and the app
    containers) or in an `iCloud` folder of `~/Library/CloudStorage`. Links are resolved
    first, and a folder that does not exist yet uses its nearest parent.
  - By Foundation: `NSURLIsUbiquitousItemKey` on the folder, which finds "Desktop &
    Documents Folders" because the path of Documents does not change. The call is made
    with `msg_send!` on classes found by name, so `Cargo.toml` does not change. It reads
    metadata only and no file in the folder.
- What it misses: another cloud service on macOS, such as Dropbox, Google Drive or OneDrive
  in `~/Library/CloudStorage`. A folder that holds a link into iCloud, below the folder
  itself. A folder that iCloud excludes inside a synced parent.
- The note says what leaves the Mac (meetings, audio, summaries), the size (about 350 MB for
  each hour of a call, in three 16 kHz files of 115 MB), the cost (iCloud storage), and the
  risk (two Macs that edit one meeting can make a conflict copy). It offers another folder.
- Not done: file coordination for iCloud (DATA-6), and a limit or a view of the space that
  audio uses (DATA-5).

### D102. minutes-core v0.34.2: pieces end at decode-group cuts, and one transcriber serves the meeting
- New fact against D49: from v0.34, core accepts a rolling piece only when its decode groups
  are exactly the groups of the whole stem (`DecodePlan::matches_span`). The rejection
  reason is "span edges are not decode-group boundaries". D49 cut a piece where core's VAD
  chunker resets. Many of those points are inside a group. With the D49 cutter on v0.34,
  core would reject most pieces and transcribe the whole meeting after Stop. Two tests that
  copy core's code also went red. The real break was larger than the tests.
- New fact against D95: D95 keeps each source's window at 1.5 pieces (180 s). A group
  closes only when the next chunk cannot join it. Kept pauses count as at most 1 s. On a
  call stem where one side speaks little, one 30 s group can span minutes. A window of 180 s
  can hold no cut at all.
- New fact: core v0.34 has public `DecodePlan::for_growing_source`, `cuts` and `matches_span`
  (UPSTREAM-PATCHES.md #16, in part), and `SpanTranscriber`, which keeps a loaded model
  across spans. At 209265f core loaded the model for every piece.
- Options:
  - (a) Stay at 209265f. Upstream is 84 commits ahead. Fixes in v0.34.1 and v0.34.2 stay
    out, among them the queued audio after a capture restart.
  - (b) Move the pin and make the two red tests green by copying core's moved constants.
    This leaves the real break. Core rejects the pieces, and no test says so.
  - (c) Move the pin. Cut at the cuts of core's decode plan. Use one `SpanTranscriber`.
    Add a test that runs core's own check on Margin's pieces.
- Pick: **(c)**. `scripts/bump-upstream.sh v0.34.2` moves minutes-core from `209265f`
  (v0.32.1 plus 6 commits, 2026-11-06) to the tag `v0.34.2` (commit `1eeef6d`).
- The cut: `piece_cut::cut` asks `DecodePlan::for_growing_source` for the cuts. It uses the
  policy of core's own recording-time cutter (`capture_checkpoint::span_cut`):
  1. Wait for a piece length (2 minutes).
  2. Prefer the cut at or after the piece length minus 15 s with the longest pause.
  3. At 1.5 pieces, take the latest cut.
  4. With no speech, cut at the piece length.
- Where Margin differs from core's policy: on speech with no cut in 1.5 pieces, Margin
  plans the whole window and takes the first cut. It uses the quiet-window cut only when
  the window is full. Core rejects a quiet-window cut, so a piece that ends there is a
  last resort. The reason is the sparse stem above: a piece that core rejects is worse
  than a long one.
- The window per source is now at most 600 s (`piece_cut::MAX_WINDOW`, about 38 MB as
  f32), not 1.5 pieces. This changes D95. A piece on a sparse stem can be up to 600 s long.
  Margin no longer copies core's chunker. The test `margin_chunker_is_cores_chunker` of
  D49 is gone.
- The group target is a copy of core's `meeting_group_target`, which is `pub(crate)`. For
  the engine whisper it is `WHISPER_GROUP_TARGET_SAMPLES`. A test reads core's source and
  fails when that function changes.
- The transcriber: `SpanTranscriber` is one for each meeting. The rolling worker thread
  owns it. It loads on the first piece and serves both stems. Margin drops it and makes a
  new one when the settings or the hints change, for example a new model in Settings. It
  is also dropped when the thread ends, at Stop or when the thread gives up. The log line
  is "rolling transcription released the model". In the e2e log it comes before the job's
  own transcription starts. If a piece is still running when `STOP_WAIT` (20 s) ends, the
  model stays until that piece ends, as before.
- Other changes in this round:
  - `build.rs` reads the minutes-core entry of `Cargo.lock`. The core commit in the job
    facts, the core label in Settings and the first log line ("Margin started ...
    core=v0.34.2") come from it. The bump script no longer edits `commands.rs`.
  - The job facts count core's rejection reasons under fixed names: `settings_or_hints`,
    `not_group_boundary`, `audio_differs`, `overlap`, `range` and `other`. The UI shows a
    short label for each. Core reworded the settings reason (see D60).
  - The rolling settings key now also has core's effective engine.
- Checked:
  - `cargo test`. Tests read core's pinned source and fail when core changes the group
    target, the inputs of the checkpoint fingerprint, the log lines and reasons that the job
    facts count, or the error texts of `ERROR_KINDS`. One test runs core's `matches_span` on
    pieces that Margin cut from synthetic dense speech and from a sparse stem. One test
    shows that a cut at a chunker reset inside a group fails the check.
  - The e2e pass with `--simulate call.wav`: 89 of 89. Core was offered 2 pieces and
    accepted 2, one for each stem (0 to 34 s of the mic stem, 0 to 50.2 s of the system
    stem). The e2e call now repeats its four turns 4 times (139 s). The e2e waits for a
    piece of each stem before Stop, because no piece is possible before a 30 s group
    closes.
  - `margin --dev rolling-job call.wav 4` (4 times real time): 4 pieces offered, 4
    accepted.
  - `margin --dev process` on the 139 s call with the small model, on synthetic speech.
    At aea3257: 16 Whisper calls, 20 transcript lines, 272 words. At v0.34.2: 5 Whisper
    calls (decode groups), 18 lines, 270 words. The words are the same. Punctuation and two
    line breaks differ. This is a sanity check, not a speed measurement.
- What changes for the user, verified in Margin: rolling transcription works with the new
  core, and core takes the pieces (e2e). The model loads once for each meeting, not for each
  piece. Settings shows the core version from the build. The job facts say why core did not
  take a piece.
- What changes for the user, from upstream and not tested in Margin (release notes and a
  source diff of `209265f` to `v0.34.2`):
  - v0.33.0: transcript checkpoints from upstream (UPSTREAM-PATCHES.md #11).
  - v0.33.2: echo suppression is on by default (`transcription.cross_source_echo_suppression
    = true`). In the final merge, mic lines of 4 or more words that almost match the system
    line at the same time are dropped. It affects calls without headphones. Margin does not
    set it.
  - v0.33.2: summaries use the configured name.
  - v0.34.0: Whisper decode groups (upstream #1345). One call decodes up to 30 s of audio,
    with a loop guard and a lost-speech guard. Final transcripts can differ in punctuation
    and line breaks.
  - v0.34.0: a retry continues where the final pass stopped (upstream #1346). The job's
    checkpoint file (`<jobs>/<id>.checkpoint.json`, transcript lines, mode 0600) stays after
    a Failed or NeedsReview job, until the job's audio is removed. Margin has no step that
    removes it.
  - v0.34.1: a restart of a dual-source capture keeps the queued audio (upstream #1376). A
    device switch in a call no longer leaves one side silent or out of step.
  - v0.34.1: a sensitive meeting started from the minutes CLI stays on until
    `minutes sensitive stop`. Margin's Start is refused while it is on.
  - No change: `markdown.rs` (no new headings or frontmatter keys), `remote_silence.rs`,
    `health.rs` and `diarize.rs`. Margin's hints for rolling are still the hints of the
    final pass (calendar off, no pre-context). Nothing that Margin calls is renamed,
    removed or gated to macOS.
- Measured on 2026-11-30, on a synthetic call. The call is 8 minutes of macOS voices in
  Hindi and English. One side speaks 65% of the time and the other side 9%. It has room
  noise, and a little of the call is in the microphone. `margin --dev rolling-job call.wav 1`
  with large-v3-turbo on a MacBook Air M4, a release build of this branch against the 0.0.11
  binary, in the order new, old, old, new, with rests of 150 s:
  - Core was offered 6 pieces (3 for each stem) and accepted 6, in both runs of the new
    build. The pieces of the sparse stem were 136 to 154 s long.
  - Whisper calls for the whole job: 31 with the new build, 67 with 0.0.11. The lost-speech
    guard decoded chunks again in 4 groups.
  - Compute of rolling transcription during the 8 minutes: 89 s and 81 s with the new build,
    150 s and 147 s with 0.0.11.
  - From Stop to the transcript: 25 s and 25 s with the new build, 61 s and 59 s with 0.0.11.
  - Transcript: 80 lines and 1,393 words with the new build, 92 lines and 1,443 words with
    0.0.11. The new build has fewer microphone lines that repeat the call (27 microphone
    lines against 41). Echo suppression dropped 3 lines.
  - Language: 19 lines have Devanagari text with the new build, 37 with 0.0.11. Whisper
    detects one language for each decode call. A group that holds Hindi sentences and
    English sentences gets one language. So more Hindi sentences come out as English text,
    and some come out in Latin letters. 0.0.11 did this too, for fewer lines.
  - The e2e pass compares the meeting that used rolling pieces with a normal run of the same
    call: 185 of 188 words are the same (a word error rate of 1.6%). At 209265f, on the
    shorter call, 69 of 69 words were the same. So "the same words" of D49 is now "almost the
    same words".
  - Synthetic voices are clean speech. These numbers do not say what a real call does. On
    8 minutes of a real call, v0.34.1 had the same timing as the pin (see below).
- Not measured:
  - Speed on the owner's Hindi and English audio. A reviewer measured v0.34.1 on 8 minutes
    of a real call: 91 chunks became 75 calls, and in 19 of 25 groups core decoded chunks a
    second time (the lost-speech guard). The timing was the same as the pin, not faster.
    Margin makes no claim of a speed gain.
  - The wait after Stop in a real call.
  - The memory of the loaded model, and the effect of echo suppression on a real call.
- Costs:
  - The model stays in memory for the whole meeting once the first piece starts, about 1.6 GB
    for large-v3-turbo. Before, it was in memory only while a piece ran. Not measured.
  - A piece on a sparse stem can be up to 600 s. A full window with no cut gives a piece
    that core rejects, and core transcribes that range after Stop.
  - Margin copies the group target, because core keeps it `pub(crate)`.

## The logo (0.0.13)

### D103. The mark is "D3, Fading M": a margin line and a sound that becomes an M
- New fact: the owner does not like the app icon and the menu bar icon, and asked for
  better and simpler ones. The old mark had a waveform, a margin rule, loops of handwriting
  and ruled lines. It lost its detail at small sizes.
- Options: four directions, A to D. The owner chose the direction D and saw four versions
  of it, D1 to D4.
- Pick: **D3**. The green line is the margin. The stroke is a sound that becomes an M. It
  keeps the idea of sound that meets the margin, reads as an M, and stays clear at 16 px.
- The app icon shows the mark at 56 % of the width of its body, with no ruled lines. The
  body, its shape and its shadow stay on the macOS icon grid.
- `scripts/make-icons.swift` has three drawings of the mark: the master, a small one for
  the menu bar and for icons with a body under 48 px, and one for the 16 px icon. The small
  ones have a higher second arch, so the M keeps its legs. The margin line sits on whole
  pixels.
- The menu bar icon stays a template image, in both states. macOS then colours it for a
  light, dark or tinted menu bar. The options for the red dot of a recording:
  - (a) Draw it in the image. A template image has no colour, so the image must stop being
    a template. Margin must then follow the colour of the menu bar by itself. That colour
    depends on the wallpaper, not only on light or dark mode.
  - (b) Draw a dot in the template. It works everywhere, but it is black or white.
  - (c) Put the dot in the text next to the icon, before the time. AppKit lets one
    character have its own colour.
  - Pick: **(c)**. The dot is red on every menu bar, the mark keeps the system colour, and
    the time keeps its text, font and colour.
- The Windows tray shows the icon with its light body, so no dark stroke is on a dark
  taskbar. Margin now takes the file drawn for the display scale (16, 20, 24, 32 or 48 px).
  Before, Windows made one 32 px file smaller.
- Not tested: the red dot in the real menu bar, and the new tray files on a Windows PC. The
  images were examined on light, dark and tinted backgrounds.

## The wait after Stop (0.0.13)

### D105. The calendar is read once for each recording, and the job gets that event
- **Changed by D118:** the hints come from a copy of core's rule, compared with core by a test, and
  not from a replay through the helper. The one read is at Start.
- New fact against D67: on 26 real meetings of December 2026 (Margin 0.0.12, core v0.34.2,
  large-v3-turbo), core refused every rolling piece in 14 and transcribed the whole call
  again. The median processing time was 1885 s, against 219 s when core took the pieces. The
  reason in all 14 was `settings_or_hints`. With three or more attendee names in the hints,
  core refused 11 of 14. D67 expected a refusal only when the event changes or the helper is
  slow.
- Cause: core read the calendar for the pieces and again for the final pass, and it hashes the
  attendee names in the order that it gets them. A test and an end-to-end run with a fake
  calendar show that another order of the same six names is enough. Core then refuses with the
  same reason. That the real calendar gives another order was seen in two repeating meetings.
- A second way, also shown in a test: when one event is in two calendars, the order of the
  answer decides which copy core takes. One attendee name is enough for that. It can explain
  the one refused meeting with a single name. Nobody checked that meeting.
- Options:
  - (a) Look up one event. Give it to the job, and make the hints of the pieces with a copy of
    core's rules, because core has no public way to make hints from an event
    (`queued_meeting_decode_hints_for_event` is `pub(crate)`). A copy can drift.
  - (b) Sort the attendees in the helper. An event that changes during the meeting still gives
    other hints, and so do two copies of one event.
  - (c) Keep the first answer of the calendar in a file, and let the helper print it at each
    later lookup. The final pass still needs the helper to answer in 3 s. Under a high load it
    did not in a test, and then core refuses every piece.
  - (d) Look up one event and give it to the job, as in (a). For the pieces, let core make the
    hints with its own public function, and give that function the same event through the
    helper.
- Pick: **(d)**. `calendar_lookup.rs` reads the calendar once on the rolling thread, before
  the first hints, and chooses the event that core chooses. It writes the event to
  `state/calendar-replay/`, calls core's `decode_hints_for_queued_meeting_at` with a time that
  no recording has, and removes the file. The helper prints the file for that time and does not
  open the calendar: `build.rs` puts Margin's `calendar/calendar-replay.swift` before core's
  `calendar-events.swift` and compiles both. `Session::finish` reports the event, and the
  recorder queues the job with it. No core code is copied or changed.
- Why it cannot drift: the final pass does no lookup, because core uses the event of the job.
  The pieces have the hints that core makes from that same event. When the hints come from no
  event (the calendar is off, there is no event, or a step fails), the job gets an event with no
  title and no people. Core then makes the same hints as without a calendar, and also does no
  lookup. A retry reads the event from the job record.
- When the first answer is empty, Margin asks once more, because core gives the same empty
  answer when the helper runs longer than 3 s.
- A recording with no pieces is queued with no event, and core reads the calendar as before.
- Details already shows how many pieces core refused, and why (D98). Nothing changes there.
- With the model Fast, the title of the meeting is not in the hints (`hinttitle.rs`).
  - New fact: core gives Whisper the hints as a sentence, and Fast can write that sentence as
    speech. On a call of 55 s with a title, the transcript had 31 words of the other side, with
    "time." in place of the first 27 s. Without the title in the hints it had 98. Balanced has
    101 with the title. Core v0.35 has a fix (upstream #1430).
  - The pieces and the final pass must agree here too. The job record of core has a title for
    decoding, `decode_inputs`, apart from the title that names the meeting. Margin sets the
    first to none after it queues the job, and makes the pieces with no title. The meeting and
    its file keep the title, also in a retry.
  - The title still chooses the calendar event. Only then it leaves the hints.
  - Not changed: the people and the title of a calendar event, and the words in Settings. Core
    takes them from the job's event and the vocabulary file, and Margin cannot take them out
    of the final pass alone. So Fast can still lose words with those.
  - Not changed: with the calendar on, a recording with no pieces keeps the title in the hints,
    because core uses it to choose the event.
- Costs:
  - The meeting takes its title and people from the calendar as it was at the first piece, about
    2 minutes after Start. An event or an attendee that is added after that is not in the
    meeting. Before, core used the calendar after Stop, and transcribed the whole call again.
  - The job record keeps the title, the start and the attendees of the event. Core never
    removes job records. PRIVACY.md says so.
  - A recording with a typed title and an event that adds nothing to the hints (no people, and
    the same words in the title) loses the `calendar_event` line in its frontmatter.
- Still open: a change of the model, the language, the vocabulary or the calendar switch that
  comes too late to make the pieces again (D60).
- Tested on 24 December 2026 with synthetic speech and a fake calendar of six people in another
  order at each read (`scripts/e2e/calendar-rolling.mjs`), debug builds, the `small` model:
  - A call of 303 s, played at twice the speed. Before: core took 0 of 8 pieces, and the
    transcript was ready 20.0 s after Stop. After: 8 of 8 pieces, and 8.0 s. One run each, and
    another end-to-end pass ran on the Mac during a part of the first run.
  - The same call at 5 times the speed, two runs each, with other work on the GPU. Before: 0 of
    8 pieces both times. After: 6 of 6 and 5 of 5. Rolling was behind at Stop, so the times
    (46 s and 75 s before, 39 s and 56 s after) say little.
  - The call has speech for all of its length, but it is short. These times do not say how long
    a real meeting takes.
- Not tested: a real calendar, and a signed build.

### D80. A vendored minutes-core with patches, at v0.34.2
- From pull request 25, where the copy was at `209265f`. Differs: the copy is v0.34.2, the
  pin of 0.0.13, and #61 is rebuilt for v0.34's decode plan.
- New fact: the next transcription and speaker gains need changes inside core: VAD and
  decoding settings, the vocabulary prompt, the speaker count, short speaker tracks, RTTM
  output, the speaker pipeline, model fallbacks, and the meeting chunker. Core has no
  settings for any of them (UPSTREAM-PATCHES.md #52–#62). The owner chose to vendor again
  on top of 0.0.13.
- Options: (a) wait for upstream. (b) A fork repository, as in D46. (c) The pristine crates
  at the pinned tag, vendored into this repository, with a Cargo `[patch]` pointing at them,
  and one commit per patch.
- Pick: **(c)**. It needs no second repository, every patch is reviewable in this
  repository's history, and the pin stays the same.
  - `vendor/minutes-core/` holds `crates/core` and `crates/whisper-guard` from
    silverstein/minutes at tag `v0.34.2` (`1eeef6d`), unchanged in its first commit. It also
    holds the files that core's build script and tests read from outside those crates: the
    Calendar helper sources, two test fixtures, an integration test that the manifest
    names, `assets/demo.wav`, `mcp/src/index.ts` and `tauri/src/audio/cue-start.wav`.
  - Its root `Cargo.toml` is upstream's `[workspace.package]` and `[workspace.dependencies]`,
    with only the two crates as members, and `[workspace.metadata.upstream]` with the tag
    and the commit. Its `Cargo.lock` is upstream's lock, pruned to those crates, so core's
    own tests build with upstream's versions.
  - `src-tauri/Cargo.toml` keeps both `minutes-core` lines on the upstream tag and adds
    `[patch."https://github.com/silverstein/minutes"] minutes-core = { path = ... }`.
    `Cargo.lock` then lists minutes-core and whisper-guard without a source. `build.rs` and
    the pin test read the tag and the commit from `[workspace.metadata.upstream]` instead.
    Settings shows "v0.34.2 + Margin patches".
  - Every patch defaults to upstream's behaviour. Margin turns patches on in `corecfg.rs`.
    Each patch has an entry in UPSTREAM-PATCHES.md, written to be sent upstream as a pull
    request.
  - The core build script compiles the Calendar helper from the vendored `scripts/`, so D67's
    helper now comes from the vendored copy.
- The rebase onto v0.34.2 (2026-12-01):
  - None of the 11 patches is in v0.34.2. #52 to #57, #59 and #62 applied without changes.
  - #58: v0.34.2 builds every summary prompt in `build_system_prompt_for_config`, so the
    switch goes through that function. The old branch first added the rule for everyone.
    Here the switch comes with the rule.
  - #60: the per-chunk whisper loop is gone. `MeetingGroupDecoder` loads the model once per
    meeting, keeps the fallback's config and puts the fallback record on its lines. The
    record joins v0.34.2's list of processing warnings. A meeting built only from accepted
    rolling spans has no record (UPSTREAM-PATCHES.md #60, "Gap").
  - #61: rebuilt. The chunker now feeds `DecodePlan`, so `MeetingChunking` goes into every
    plan: the whole-file pass, checkpoint spans, the recording-time cutter and Margin's
    `piece_cut`. A cut after a padded chunk is the pad closer to the chunk's end. A rolling
    piece after a pause shorter than 0.8 s plus the pad does not match, and core decodes it
    again after Stop.
  - The old branch's two review-fix commits stay separate commits. Their summary part is
    in #58.
- How to rebase onto a new upstream ref:
  1. List Margin's patch commits: `git log --oneline -- vendor/minutes-core`.
  2. Run `scripts/bump-upstream.sh --no-build <ref>`. It moves the pin and re-seeds
     `Cargo.lock`.
  3. Replace `crates/core`, `crates/whisper-guard` and the extra files with the new ref's
     copies (`git -C <checkout> archive <ref> <paths>`), copy upstream's root
     `[workspace.package]` and `[workspace.dependencies]` and its `Cargo.lock`, set
     `[workspace.metadata.upstream]`, and commit that alone ("vendor pristine minutes-core
     <ref>"). `cargo metadata --offline` in `vendor/minutes-core` prunes the lock.
  4. Cherry-pick each patch commit in order (`git diff A B | git apply --directory=...`
     works across repositories), and fix any conflicts. Where the code moved, adapt the
     patch, keep its default equal to upstream, and say so in its entry.
  5. Run `cargo build` and `cargo test` in `src-tauri`, and core's lib tests for the touched
     modules with their own `CARGO_TARGET_DIR`. Run any failing core test on the pristine
     copy too. Cargo drops the source lines for the two patched crates from the lock again.
  6. A patch that upstream has merged is dropped. When none are left, delete `vendor/`, the
     `[patch]` table and `[workspace.metadata.upstream]`, and Margin is back on plain
     upstream.

## Ported from pull request 25 (0.0.12)

Each decision in this section comes from pull request #25 (author Sumanth Udupi). Margin
ported the feature by hand onto the code of 0.0.12, not with a merge. The first line of each
decision says what differs from the pull request.

### D67. Calendar lookup comes back as an opt-in, with a banner that starts notes
- **Changed by D118:** the switch is in Settings → Calendar, on both systems, with links and
  accounts beside the calendars of the Mac. The offer says *Record call*.
- **Changed by D105:** Margin looks up the event once and gives it to the job. A calendar that
  changes no longer makes core refuse the pieces.
- Ported from pull request 25. Differs:
  - The helper comes from the pinned minutes-core, not from a vendored copy, and the app
    asks for access in its own process: the helper of core v0.34.2 never asks.
  - The rolling thread makes its decode hints with the same calendar lookup as core's
    final pass, so that the calendar does not bring issue #29 back.
  - The QA bridge and the dev CLI refuse the switch by design, not with a flag.
  - The offer uses the path of the call banner: an in-app banner, and a notification with
    *Start notes*.
- New fact against D9: the owner asked for it. Google Meet runs in a browser, so the call
  banner (process names) never sees it, and meetings were named with the first words
  spoken. A calendar event has the title, the people and the call link. D9's reason was a
  prompt that nobody asked for, in the middle of processing. With this decision, the prompt
  follows the click that asks for it.
- Options: keep the calendar off, turn it on for everyone, or a switch with its own
  permission step.
- Pick: **a switch**, *Start notes from my calendar* in Settings → Recording and on the
  last setup step (D74), off by default. Not offered on Windows.
  - **Access.** Turning the switch on brings the window forward and asks macOS for full
    Calendars access before anything is saved (`calendar_access.rs`, and
    `calendar/calendar-access.swift`, a static library that `build.rs` links into the app).
    Margin then reads the answer through the helper's `--status`, for up to 2 minutes. Only
    full access saves. Denied, restricted, write-only, no answer and a missing helper leave
    the switch off, with one sentence that says which. Turning it off never asks.
  - **Config.** The switch sets core's `calendar.enabled`,
    `calendar.use_event_title_for_meeting_title` and `calendar.require_attendees_or_url`
    together. So the worker names a meeting with no typed title from its event, and ignores
    focus blocks.
  - **The helper.** `build.rs` compiles core's `scripts/calendar-events.swift` with its
    `calendar-helper-Info.plist`, with core's own flags, from cargo's checkout of the pin.
    It finds the checkout with `cargo metadata --offline`, as the tests do (`coresrc.rs`).
    No core file is in this repository. The build stops with a message when the files are
    not there. Tauri bundles the helper as a second `externalBin` for macOS, next to
    `margin-speech`. Core looks for it beside the binary first. `tauri.windows.conf.json`
    sets `externalBin` to null, so the Windows build never asks for it.
  - **Signing.** `entitlements.plist` gets `com.apple.security.personal-information.calendars`,
    as upstream's app has. `release.sh` fails when the app lacks it, and when
    `Contents/MacOS/calendar-events` is missing, unsigned or without the hardened runtime.
    It only warns when the helper lacks the entitlement, as it is not known whether macOS
    needs it on the helper.
  - **The watcher.** `calendar_watch.rs` checks every 30 s while setup is done, nothing
    records and the switch is on (`schedule_events(5, 2)`). An event that starts within a
    minute, or started up to 5 minutes ago, and has a call link or two or more attendees,
    gets one offer: a banner, and a notification with *Start notes*. *Start notes* starts a
    call recording under the event's title, then opens the call link when it is an
    `https://` link. Nothing records without that click.
  - **Rolling transcription.** With the calendar on, core's final pass looks up the event
    at the job's `recording_started_at`, and puts its title and attendees into the decode
    hints. The rolling thread makes its hints with
    `transcript_checkpoint::decode_hints_for_queued_meeting_at`, the fixed title (D96) and
    the same start time that the recorder gives the job. So the hints of the pieces and of
    the final pass match. The lookup runs the helper for up to 3 s, so it runs only on the
    rolling thread, when the first piece starts and after a change of the config or the
    vocabulary (D60). Start, capture and Stop make no hints. With the calendar off, the
    lookup finds no event, and the hints are the same as before.
  - `use_event_title_for_meeting_title` changes only the title of the meeting. A typed or
    queued title wins, and the decode title stays the fixed title.
- Costs:
  - Core reads the calendar from the worker and the rolling thread too, as D9 said. With
    access granted in the foreground first, that read raises no prompt.
  - When the calendar changes between the first piece and Stop (a new title, a new
    attendee, a new event at the same time), or a helper call runs past 3 s at one of the
    two lookups, the hints differ. Core then rejects the pieces and transcribes the whole
    meeting after Stop, as in issue #29. Core has no public way to take the event that the
    rolling thread found, so Margin cannot pin it.
  - A first piece that starts less than 60 s after Start makes core look up the events
    around now, not around the start. With pieces of 120 s, this does not happen in the
    app.
  - A config file with no `[calendar] enabled` key turns core's lookup on, as core's
    default is on. Margin always writes the key.
- Not tested:
  - The prompt, the grant, and a read of a real calendar. No test, e2e check or manual run
    started the real helper. The e2e pass runs a copy of the binary with a fake helper
    beside it, and the pass checks that the fake was never called.
- Tested with a fake helper (`scripts/e2e/calendar-rolling.mjs`, 30 November 2026): the
  dev CLI `rolling-job` ran the call fixture from a copy of the binary with the calendar
  on. The fake helper ran 3 times, each time with the same reference time (the start of
  the recording). Core took 2 of 2 pieces, and the meeting got the event's title. In the
  negative control, the fake gave another title from its second call on: core rejected
  2 of 2 pieces with the label `settings_or_hints`. So the check can fail.
  - Whether Tauri signs the helper with the entitlements file, whether the grant to Margin
    covers the helper that it starts, and whether the prompt names Margin. Only a signed
    build with a real calendar shows these.
  - The banner and the notification against a real calendar.
  - Core's helper reads the call link from the event's location. A Google Meet link that
    is only in the event's notes or conference data is not seen. Such an event qualifies by
    its attendees, and *Start notes* records without opening the call.

### D68. A silent microphone gets a warning thirty seconds in
- Ported from pull request 25 (the final rule of its commit `38b7a84`). Differs: the rule is a
  third rule of `capturewatch.rs` (D99), not a separate event and banner. The chip and the
  live view show it through `capture_alert`, and it has one notification.
- New fact: a 75-minute call on a Bluetooth headset kept only the other side. The
  microphone stem peaked at 0.002 of full scale for the whole call, and nothing said so.
- Pick: 30 s after Start, the recorder reads the peak of the last 20 s of the microphone
  track: the voice stem on a call, the meeting file in person. A peak under 0.004 shows
  "Margin hears almost nothing from your microphone. Check that the right microphone is
  selected and not muted." After a warning, the recorder reads the peak again every 5 s,
  and takes the warning back when the peak reaches 0.004. Then it checks no more. The
  recording goes on in every case.
- `Watch` stays pure: `wants_mic_peak` says when the recorder must read the 20 s of audio.
  It reads them at most once each 5 s, not each second.
- One system notification per recording, when the warning first shows.
- Rank when two alerts are true: the stall (D99) first, then the silent microphone, then
  the silent other side. A stall means that no file grows, so a peak is old data: the
  recorder does not read it during a stall or after a gap. Core's detector counts the
  other side only while the microphone has speech, so a silent microphone and a silent
  other side are rarely true together. When they are, the microphone is the cause that the
  person can fix.
- Why the peak, not the loudness: a quiet room has a low average, but a working microphone
  passes 0.01 within seconds (typing, breathing). A dead one does not.
- Cost: a working microphone in a silent room for 20 s can warn once. The text only asks
  for a check. A microphone that stops after the first check is not found by this rule.
- Not tested on a real device. The tests drive `Watch` with a fake clock and given peaks,
  and read the peak of a small WAV file.
- Revised (pull request 25's banner parts, 1 Dec 2026): the live view's alert has *Change
  microphone* when the alert is this one (`capture_alert_mic`), and it opens Settings →
  Recording. While a recording runs, Settings opens on Recording, not on the section shown
  last, and the toolbar says *Recording* beside the timer. No separate banner and no
  `MicWatch`: `Watch` already reads the peak again and takes the warning back.

### D73. The notes get the keyboard back after Settings, and a stray key goes to them
- Ported from pull request 25. Differs: there is no microphone banner in this code, so only
  Settings gives the focus back. The rule for a key is a pure function (`keyGoesToNotes` in
  `src/notesFocus.ts`) with tests.
- New fact: during a recording, Settings hides the live view with `visibility: hidden`. A
  hidden field loses its focus. After Settings closed, typing went nowhere, and the notes
  lost those words.
- Pick: `LiveView` knows when Settings covers it (`active`). When the view shows again, the
  notes take the focus, unless a field already has it. While nothing editable has the focus,
  a printable key without ⌘, Ctrl or Alt moves the focus to the notes, and the browser types
  the key there. Space does this only on a bare page, because on a button it presses the
  button. The notes editor puts the caret at the end of notes that are already there.
- Cost: a key on a focused button, for example in a dialog, also goes to the notes.
- Not tested: the caret in the real WebKit view after Settings closes. The e2e pass checks
  the focus.

### D74. Setup offers the calendar switch
- Ported from pull request 25, the calendar part only. The Margin Desk and Knowledge lines
  and the new shortcut wording are not ported.
- Revised (1 Dec 2026): the shortcut wording is ported. The last step says "In Margin. ⌘⇧R
  records a call, ⌘⇧I a meeting in the room. To start from any app, turn on a shortcut in
  Settings." The shortcut switch in Settings says that ⌘⇧R and ⌘⇧I work inside Margin
  without it. The last step also says that Margin Desk is in Settings → Knowledge (D70).
- New fact: the calendar switch (D67) is off on a new install, so nobody would find it.
- Pick: the last setup step has the switch *Start notes from my calendar*, off, with the
  line that macOS asks to read the calendar when it is switched on. It saves at once
  through `save_settings`, which asks macOS and refuses without access. The step then
  shows the refusal, and the switch stays off. While macOS asks, the switch and *Finish*
  are disabled.
- The switch is not offered on Windows, where calls cannot be recorded (D61).

### D76. UNKNOWN is shown as "Unknown speaker"
- **Changed by D106:** an unknown stretch takes no number, so the numbers have no hole.
- Ported from pull request 25 with no change.
- New fact: core writes `UNKNOWN` for a stretch that it could not match to a speaker. The
  chip showed it in capitals.
- Pick: `UNKNOWN` is a raw label, like `SPEAKER_n`. It shows as *Unknown speaker* with the
  dashed chip of an unnamed speaker. The other speakers keep their numbers. The file keeps
  `UNKNOWN`.

### D77. Ask says that it is Claude only
- Ported from pull request 25. Differs: the sentence is in the UI, under the backend's
  sign-in message, not in the backend's message.
- New fact: Ask runs the user's `claude` CLI with read-only tools (D26). The summary engine
  does not matter to it. With Ollama, or with summaries off, "Claude is not signed in" read
  as if Ask could use something else.
- Options: Ask through Ollama (it cannot be held to read-only files the way
  `claude --tools Read,Grep,Glob` is), or say it plainly.
- Pick: say it. When Ask is not ready, the callout says that Ask always uses Claude Code and
  ignores the summary engine. The input is off, with the placeholder "Sign in to Claude to
  ask".

### D78. Paths show `~` for any home folder
- Ported from pull request 25 with no change in the rule. The home is learned from
  `folder_choices().default_dir`, which already existed.
- New fact: `tildify` knew only `/Users/<name>`. A home elsewhere (a sandbox, Linux,
  Windows) showed the full path on the home page, in setup and in Settings.
- Pick: it also knows `/home/<name>` and `C:\Users\<name>`. For a home with no such shape,
  the app learns it at boot from the default meetings folder, which is always
  `<home>/Documents/Meetings` (`paths::default_output_dir`). A known shape wins, because
  Windows can move Documents into OneDrive. A longer folder name that only starts with the
  home (`/Users/username` for `/Users/user`) is not shortened.
- Cost: one more command at boot, before `boot`.

### D79. Search shows the spelling it used
- Ported from pull request 25 with no change in the answer. Differs: a correction that
  finds nothing is not shown.
- New fact: the backend can now correct a typo in a meeting search ("warrnty", D93).
- Pick: `search_meetings` answers `{ hits: [{ path, excerpt }], corrected: string | null }`.
  When `corrected` is a string, the sidebar shows *Showing results for "<corrected>"* under
  the search box. The UI also accepts the bare list of an older backend, and treats null as
  absent.

### D93. Search tries the closest library word when nothing matches
- Ported from pull request 25 with the same rules. Differs: `library::search_in` takes the
  meetings as an argument, so the tests run without files.
- New fact: "warrnty" found nothing. Margin's search is its own substring scan, not core's
  index, so the fallback is Margin's.
- Pick: with no hits, each query word of 3 letters or more that is not a word in the
  library is replaced by the closest library word within 2 edits (1 edit for words of 3 or
  4 letters, a swap of two neighbor letters is one edit, ties go to the more frequent
  word). The search runs again with that query. A correction that finds nothing is
  dropped, and the answer is the empty result of the typed query.
- Cost: the extra pass reads every file once more, and runs only on a search with no hits.
  Measured on 300 generated meeting files (3.4 MB, 9,089 distinct words), debug build, this
  Mac, median of 5 runs: a search with hits about 6 ms, no hits and a correction about
  150 to 160 ms, no hits and no correction about 136 to 140 ms. A release build is faster.
- Not measured: a real library, which has more distinct words, and a release build.

### D94. A model's lead-in line is removed from the summary
- Ported from pull request 25. Differs: the edit goes through Margin's section parser
  (`library::section_spans`), and a guard (`only_section_changed`, the guard of the notes
  save made general) refuses a write that would change any byte outside `## Summary`. The
  silence scrub, the no-speech rule and the title rules of the pull request (D71, D90, D91,
  D92) are not ported.
- Revised (1 Dec 2026): the silence scrub, the no-speech rule and the title rules are now
  ported (D71, D90, D91, D92). The scrub runs before the summary, and the chatter rule here
  runs after it. The vendored core's prompt rule (UPSTREAM-PATCHES #58,
  `summarization.no_lead_in`) is now on as well, so the model is asked not to write the
  lines that this rule removes.
- New fact: a summary began "Based on the transcript provided, here is a structured summary
  of ...". The model answered in free text, and core stores that as `## Summary`. The prompt
  is core's, so Margin does not edit it.
- Pick: after each summary that Margin starts (the summary after a meeting is ready, and
  *Summarize again*), Margin removes the first line of `## Summary` when it reads as an
  assistant's lead-in ("Based on the transcript...", "Here is...", "Sure..." and it names a
  summary or an overview), and a last line that offers more ("Let me know if..."). Nothing
  else in the summary changes. The edit runs under the lock that the summary run holds. The
  file is not written when nothing changes.
- Cost: a real first line that starts like a lead-in and names a summary is removed. A last
  line in an open code fence is never removed.

### D106. One person has one name in the transcript
- New fact: 31 real calls with both sides had a median of 5 labels and a maximum of 7. In
  24 of the 31, the owner's own side had two names, "You" and "Speaker 1". It is mostly a
  labelling fault. Core writes `[SPEAKER_2 1:05] [SYSTEM] text` for a line that it matched
  to a voice, and `[SYSTEM 1:09] text` for a line that it did not match. Margin showed the
  two labels as two people. Core v0.46 writes the same labels.
- New fact, from core's source (`diarize.rs`, v0.34.2 and v0.46.0): in a call, `SPEAKER_0`
  is the microphone side, the voices of the other side start at `SPEAKER_2`, and
  `SPEAKER_1` is loud call audio in which the speaker model found no voice. So
  `[SPEAKER_1 m:ss] [SYSTEM]` says no more than `[SYSTEM m:ss]`. It is not a person.
- New fact: in 4 of the 31 calls, the call side had under 1 % of the words. Such a recording
  is a meeting in one room, made with *Record call*. The microphone hears several people,
  and the first rule showed all of them as "You".
- New fact: in 3 of the 31 calls, a name that was only a guess showed on lines that had only
  a side label. `speaker_map` says how sure each name is (`source` and `confidence`).
- Options:
  - Rewrite the labels in the files. The file format must stay, and a wrong join could not
    be undone.
  - Join every label of a side, and every voice under 2 % of the words. In the measurement,
    28 of the 31 calls then have 2 labels. But several remote people often show as one
    "Them", which hides real people.
  - Join the labels when Margin reads the file, and only where one person is the safe
    answer. Older meetings get better at once.
- Pick: the last one. `people.rs` has the one rule. The meeting view, Copy, the action
  items, the rename and Ask use it. The rules:
  - The microphone side is one person, "You". A second voice there is its own person only
    when someone named it, or when it has 20 % or more of the words of that side. A smaller
    voice is more likely the owner's voice split in two, or the other side that comes back
    through the speakers. The 20 % is a choice, not a measurement. The present core gives
    the microphone side one voice only, so this rule is for names and for a later core.
  - On the call side, each clear voice is a person. A voice is tiny when it has under 2 % of
    all words and under 20 s of speech. It must be under both limits, so a person who said
    little in a long call stays.
  - Tiny voices and lines with only a side go to the one person on the call side, when there
    is one. With two or more, they show as "Them" in a quiet style after the people. Margin
    does not know whose lines they are.
  - A meeting in person has no sides. A tiny voice goes to the one person, or to "Unknown
    speaker" when there are more people. `UNKNOWN` lines always stay "Unknown speaker".
  - A name wins over every rule: Margin never joins two different names, and a named voice
    is never tiny. The same sure name on two labels is one person.
  - When the call side has under 1 % of all words, the microphone side is not one person. It
    follows the rules of a meeting in person, and no line shows as "You" because of its side.
    A few lines on the call side with no clear voice and no name show as "Them" in the quiet
    style. One name that the user gave to all microphone lines still goes to the one voice
    there. The 1 % is a choice.
  - A name is sure when it is in the line text, or when `speaker_map` has it as `manual` with
    high confidence, or with neither field (written by hand). Each other name is a guess. A
    guess shows on the label that it was made for. It goes to no other label, and it joins
    nothing. The other lines of that person stay "You", "Them" or "Unknown speaker".
  - One exception: core puts the name from Settings on `SPEAKER_0` (`deterministic`). In a
    call, that name is as sure as the rule that the microphone is the owner. In a room, it is
    a guess. Without the exception, a call could show the owner twice, as a name and as "You".
- Numbers are the order of the first line among the people. "You", "Them" and "Unknown
  speaker" take no number, so they leave no hole. A person with a name keeps the place:
  after "Speaker 1" becomes Priya, "Speaker 2" stays "Speaker 2". The other option, to
  count again after each name, gives the number of one voice to another voice while the user
  names people one by one. The user could then save a name on the wrong voice.
- A name that the user gives to the `UNKNOWN` lines takes no number either. The chips of the
  lines that no person can have for certain come last. This replaces "The other speakers
  keep their numbers" in D76. The chips read "Speaker 1, Unknown speaker, Speaker 3", and it
  looked as if Margin lost Speaker 2.
- Rename: every label of the person gets the name, in one write. `speaker_map` gets an entry
  for each label. The voice memory gets the sample of the one clear voice. When the labels
  have no clear voice, or more than one, Margin saves no voice and says so. "SYSTEM" and
  "MICROPHONE" in the text of a summary are normal words, so they change only as the owner
  of an action item (`@SYSTEM`).
- Check and undo: a chip names its labels in the tooltip. *Show file labels* shows each
  label alone, and a rename there names only that label. A voice with its own name is not
  joined again. The switch is not remembered, and nothing is written until a rename.
- Cost: a rename of a joined person is written in the file, so the labels under it cannot
  be split again later. A guest who says little at the owner's microphone shows as "You". A
  remote person who says very little in a call with one other remote person shows as that
  person. *Show file labels* finds both before a rename. A voice with a guessed name can show
  next to a "Them" or "You" that is the same person, until the user renames one of them. A
  call in which the other side only listens counts as a room.
- Not measured: the number of names per call with these exact rules on the 31 real calls. Not
  measured: how many voices core finds at the microphone in a room that was recorded as a
  call. With one voice, the whole room shows as "Speaker 1".

## The meeting page after the calendar, 2026-12-24

### D109. The top of a meeting: one line of facts, names for people, two lines of title
- New fact: with the calendar on (0.0.12), the attendees are often raw email addresses. macOS
  gives the address as the name when the calendar has no name. The row then ran under the
  transcript, a long title was cut in a word, and three more lines came before the notes. The
  player could show "0:00 / 0:00".
- People. Options: (a) ask core for names. Core passes on what macOS gives, so there is no name
  to ask for. (b) Write names into the file. That changes what other tools read. (c) Make a name
  from the address when the page shows it.
- Pick: (c), in `src/people.ts`. "daniel.okafor@example.com" shows as Daniel Okafor, with the address
  in the tooltip. The file keeps the address. The people filter matches what the file has, and it
  also matches a plain name with an address that gives the same name. Two addresses are always
  two people.
- You show as *You*, at the end. An address counts as yours when it has each word of the name in
  Settings, or is exactly that name. A first name alone is not enough, because a colleague can
  have the same one. So an address with no trace of your name shows as another person.
- More than 6 people show as 5 and "+N more".
- The ready time of D58 stays. It moves into the line with the date, and so does *Details* (D98).
  The two parts of the ready time have a comma, because the dot separates the parts of the line.
- The title is a text area, because a text field cannot wrap. At rest it shows two lines and "…".
  With the caret in it, it shows all of its text. Return saves, and never adds a line.
- The player. WebKit gives the length only after it reads the start of the audio, and gives 0 when
  the size in the WAV header is 0. The page shows the length from the meeting file until the audio
  gives a real one.
- Not measured: which of the two causes is the usual one. Both show the same text, and a
  user's own files were not opened.

### D110. Not used
- It was "Unknown speaker takes no number". That rule is now a part of D106.

### D111. A text that Margin refuses stays in the box
- Ported from pull request 25 (its D75) with no change in the rule.
- New fact: a refused text in Settings was replaced by the old value. The message said why, but the
  text was gone.
- Pick: `save` answers with the reason, or null when the change is saved. The box keeps the text,
  has `aria-invalid`, a red border and the reason below it. An edit clears the mark.

### D112. The meeting page is quieter
- New fact: the owner does not like how the meeting page looks and feels. A UI audit named the
  causes. The actions looked like the links above them. Each name was underlined. The ready
  time stayed on the page for ever. About eight empty ruled lines sat under short notes. All
  speakers had one colour. A rename needed a name that the calendar already gave.
- Actions. Options: keep the links, an icon toolbar, or small quiet buttons. Pick: the buttons,
  with their words. One button is filled, *Summarize*, and only when the meeting has no summary.
- A person's name is underlined only under the pointer or the keyboard focus. "+7 more" and
  *Show fewer* are a little heavier, so they read as controls.
- Ready time. This changes D58 and D109: the time is news for a short while, or when the wait
  was long. It is in the line at the top when the meeting got ready in the last 5 minutes, or
  more than 10 minutes after *Stop*. Else it is the *Ready* row in *Details*. Margin takes
  "now" when you open the meeting, so the line does not move while you type. The 5 and the 10
  are choices, not measurements.
- The notepad of a finished meeting shows 3 ruled lines and grows with the text. The notepad of
  a recording keeps its tall box, because notes are the main thing there.
- Speaker colours. Six colours, then they repeat. You keep the green. Lines of no certain
  person are grey. There is no red, because red means live. The sixth colour is magenta. A
  teal was too close to the green and to the blue. The name is always there, so the colour is
  never the only sign. Each colour reaches WCAG AA (4.5:1) on the paper and on a chip, in
  both themes.
- The colour follows the place of the voice among the voices of the file: each `SPEAKER_n` in
  the transcript and in `speaker_map`. A rename keeps the label in `speaker_map`, so a name
  moves no colour, also when two voices get one name. Lines with only a side, or `UNKNOWN`,
  have no voice and take no colour. The other options, the order of the people on the page or
  of their first lines, move colours after a join.
- A chip has a thin solid edge in a quiet tint of its colour. Dashed edges made each speaker
  with no name look like a fault, and seven of them were the busiest thing on the page. Your
  chip has no edge, because you need no name. A speaker with no name shows the hand pointer,
  and the tooltip says *Name this speaker*.
- Rename offers the people of the meeting who no speaker has yet, above the text box. A click
  fills the box and moves the focus to *Rename everywhere*. Return or one more click confirms.
  Nothing is written and no voice is saved before that. Options: rename on the first click,
  put a guess in the box, or fill the box on a click. Pick: the last. A wrong name on a voice
  is hard to see later, so Margin selects none and renames on no single click. Your own name is
  offered for your lines, and when no speaker is you. An address with no name in it is not
  offered.
- A click on the empty paper below the notes puts the caret at the end of the notes. The short
  notepad would otherwise lose the large place to click.
- Cost: a confirm of a wrong name with *Recognize this voice* on saves a voice sample under
  that name, until you forget that voice in Settings. A very small voice keeps its place when
  its lines show as *Them*, so a colour can be skipped, and two people six places apart share
  a colour.

## Folders and Claude accounts (0.0.13)

### D107. Folders for meetings, and a wall between Claude accounts
- New fact: the owner keeps work and personal meetings in one Margin, and has a Claude
  account for each. Margin ran `claude` with one sign-in for every meeting, and Ask could
  read the whole meetings folder. There was also no way to organize or hide a meeting.
- **Storage.** Options: (a) real subfolders of the meetings folder, (b) a key in the
  frontmatter of each meeting, (c) a list in Margin's own settings.
  - Pick: **(a)**. The place of the file is the one answer to "which folder". Obsidian
    shows the same folders. The working directory of a `claude` run is then the folder, so
    a list cannot disagree with what a run can open. (b) changes the meeting format, and
    (c) leaves all files in one directory, so Claude would have to be told what to skip.
  - Everything below a folder belongs to that folder, at any depth. Margin lists it there.
  - A meeting in the meetings folder itself, or in a subfolder that Margin does not know,
    is in *Not sorted*. A meeting in the subfolder `Hidden` is hidden. Hidden has its own
    directory, because a mark on a meeting in a folder would leave it readable there.
  - The name of the folder is the name of the directory. Margin refuses a name that macOS
    or Windows cannot store. A directory that is there already is used, with No Claude.
    Two names can be one directory (another case, another Unicode form). Margin compares
    the directories, and refuses a second folder for one directory.
  - The colour, the rules and the account are in `folders.json` in Margin's own folder.
    `state/wall` says a second time that the wall started. So a `folders.json` that is gone
    closes the wall and does not open it.
- **Moves** (`moves.rs`). A move takes the meeting file, the audio, the stems, the voice
  data and the hidden backups (D10), or nothing. Margin writes a journal, reserves each
  name, and renames file by file. An error puts back what moved. After a crash, the next
  launch does. A name that is in use gives all files of the meeting the same new number.
  - Core's job records, the speaker confirmations and the Ask conversation follow. An old
    path still opens the meeting, so a notification or a late save of notes works.
  - While core still finishes a meeting, core writes to its path. The move then waits in
    `drafts/<job>.folder` until the job ends.
- **The wall** (`wall.rs`). Each start of `claude` needs a grant: one directory and one
  account, made from the place of the file at that moment. *Not sorted* and *Hidden* give
  none.
  - A run is refused when Margin cannot check a directory of the folder, when a link leads
    out of the folder, and when a file has a second name (a hard link).
  - An account is a `CLAUDE_CONFIG_DIR` of the CLI. Claude Code documents it for more than
    one account. The CLI keeps one sign-in for each directory, on macOS in a Keychain entry
    for that directory. Margin starts the CLI without every `ANTHROPIC*` and `CLAUDE*`
    variable, because a key there wins over the sign-in.
  - The user picks an account by the email that `claude auth status --json` reports. Margin
    asks again before each run. Another email, another organization, an API key, or no
    answer stops the run with a message. Nothing falls back to another account.
  - Claude Code puts the content of a file in the prompt when the text has `@/path/to/file`,
    also with no tools. A meeting can hold such text. Three guards: the restricted mode
    (`CLAUDE_CODE_RESTRICTED`) holds a run to its directory,
    `CLAUDE_CODE_DISABLE_ATTACHMENTS` turns the feature off, and Margin breaks each `@path`
    in the text. The safe mode (`CLAUDE_CODE_SAFE_MODE`) keeps hooks, plugins and CLAUDE.md
    of the account out. All three names are in the documentation of Claude Code. A CLI from
    before 2.1.248 has no restricted mode, and Margin does not use it with folders.
  - Ask runs in the directory of the folder with the flags of D27 and `--restricted`. A
    conversation belongs to one folder and one account. After a change, Claude gets no
    session and no earlier turn, and the window says so. The same happens to every
    conversation of a folder when a meeting leaves it, because `--resume` sends again what
    Claude read before.
  - With folders there is no Ask about all meetings. The user picks a folder. Options were
    a run for each account and one merged answer. That needs a third account to merge.
  - Core starts `claude` for a summary itself, from the environment of the process. Options:
    a wrapper script (quoting differs on each system), a change of the environment of the
    app (it reaches every thread), or a second process. Pick: the Margin binary starts
    again with `--claude-job`, with the account in its environment. Its directory holds only
    the summary instructions. A move or a new account stops it, and the summary starts
    again with the folder of that moment.
  - Core sends a long meeting in parts, with one start of `claude` for each. The account can
    change between two parts. Options: a change in core, a watch on the sign-in while the
    run goes on, or a step between core and `claude`. Pick: the step. The agent command in
    that process is a script named `claude` that starts Margin with `--claude-relay`. It
    asks who is signed in, breaks each `@path`, and starts the real `claude` with Margin's
    own arguments. So each part has its own check. A watch would see a change too late.
- **The other engines.** Core knows more engines than Settings offers. "auto", and a config
  with no engine, let core look for any agent CLI. With folders, Margin runs only Claude,
  with a grant, and Ollama. It refuses the rest with a message.
  - Ollama has no account. *Not sorted*, *Hidden* and a folder with *No Claude* may use it
    only when it runs on this computer (a loopback address, no proxy) and the model is not a
    cloud model of Ollama. Ollama itself says which models are remote. A folder with an
    account may use any Ollama that the user set.
- **Hooks of core.** `[hooks] post_record` starts a program of the user with the path of each
  new meeting. At that moment the meeting is in no folder. Options: run it after the
  meeting has its folder, or not at all. Pick: not at all with folders. Margin does not know
  what the program does with a meeting, and Settings does not offer hooks. The log says so.
  Core's knowledge base is off with folders for the same reason. Without folders, both work
  as before.
- **More than one Margin.** The app takes a lock on its data folder at launch. A second start
  shows the first window and ends. `margin --dev` and the worker do not take it. So moves
  and runs also use file locks: a move is refused while another process uses the meeting.
- **A hidden start of `claude`.** With the engine "none", core still sends the first 3000
  characters of a transcript and the attendees to `claude`, to match speakers to names
  (`run_speaker_mapping_via_agent`). The worker always runs with "none" (D40). So a meeting
  with a calendar event went to Claude although the user chose *No summaries*. The worker
  now does this only when the user chose Claude for summaries and has no folders.
- **Rules.** A folder can list domains and addresses. When a meeting is ready, Margin looks
  at the people invited to its calendar event. One folder matches: the meeting goes there.
  **Changed by D118 on 25 December 2026:** this happens only after a click. You start the
  recording from Margin's message, or you say yes to "Is this…?". A recording that you start
  yourself stays in *Not sorted*. The reason is in D118.
  None or two match: *Not sorted*. A second event at the same time that belongs to another
  folder also gives *Not sorted*, because core picks between two events by time alone.
  Core gives only names, so Margin reads the addresses itself (`calendar-people.swift`).
- **The event of a meeting.** The third review found an event that took the place of one that was
  gone, and an event long after the start. D118 then ended the search for the event of a new
  meeting: the click names it.
  - *Sort them now* still finds the event of an old meeting in the calendar. It is the event with
    the title in the file and the nearest start. It must be on when the recording starts, or start
    in the next 10 minutes. When it is gone, or has another title, the meeting stays.
  - The job record keeps the title and the people of the event, also after a move. It is in
    Margin's own folder, and no run of `claude` can read that. So Margin refuses a folder that
    holds its own files. Before, a meetings folder above that place made this possible.
- **The names of the speakers.** Ask gives Claude the list of D106. It comes from the file of
  the one meeting. It goes through the same guard for `@path` as the text of the meeting. A
  question about a folder has no list. A rename offers only the people of that meeting.
- **The search** is for the user, so it looks in every folder but *Hidden*. The correction of
  a typo uses only the words of those meetings. No part of a search goes to Claude.
- **The look.** The folder of a meeting is one part of the line with the facts (D109): a small
  square in the colour of the folder, and its name in the text colour of the line. Options:
  a chip in a row of its own, or a chip beside the people. A chip looks like a speaker, and
  coloured text means a speaker (D112). So a folder never has coloured text.
- **Upgrade.** Options: (a) put every old meeting behind the wall at the update, (b) give
  every folder the old account, (c) change nothing until the user makes a folder.
  - Pick: **(c)**. A user with no folders keeps today's behaviour, byte for byte in the
    command and its environment. The first folder, or the first hidden meeting, starts the
    wall, and a dialog says what changes. The wall then stays, also when the last folder is
    deleted: a delete must not open meetings to an account. A Reset that keeps the meetings
    keeps the folders, with no account and no rule. A `folders.json` that cannot be read
    counts as "wall on, no accounts".
  - The first folder is refused while the worker runs, while a job waits, and while a
    summary is written. Each of them started without the wall and can still send text.
- Cost: with folders, core does not guess speaker names with Claude. A name that a voice
  match or a two-person invite gives still works.
- Not done on purpose: tags, folders in folders, and an MCP setup in one click. The MCP
  snippet in Settings is for one folder when folders exist. D113 replaces the snippet with a
  server of Margin.
- An independent review attacked the first version of the wall and found these holes: the
  engine "auto", a missing `folders.json`, `@path` in a meeting, Unhide by file name, files
  below a folder, the parts of a long summary, and more. Its tests are
  `src-tauri/tests/wall_attacks.rs`.
- A second review found five more holes. All are closed:
  - A Reset with a lost `folders.json` opened everything, also *Hidden*, because it removed
    `state/wall` before it looked. The folders now come first, and a Reset that keeps the
    meetings never removes the marker.
  - A second name of a meeting was not found when the name ended in `.wav`. Core makes a
    second name for a recording while it saves it, so audio must stay allowed. The first bytes
    of the file decide now, for WAV, MOV, m4a, MP3, AAC and Ogg.
  - *Unhide* matched two meetings with one file name and no date. No date is now no match.
  - Rust counts U+0085 as a space, and the CLI does not. So `@x`, U+0085 and a path went
    through the guard for `@path`.
  - `margin --dev process` and `rolling-job` ran core's queue with their own config. They now
    take the config of the worker.
- A third review found an event that took the place of one that was gone, an event long after
  the recording, and a Reset that deleted the meetings but left some in deep folders and opened
  the wall. The marker now stays while a subfolder of the meetings folder has a note in it.
  Its tests are `src-tauri/tests/wall_attacks_3.rs` and in `placement.rs`.
- The tests of the second review are `src-tauri/tests/wall_attacks_2.rs`. `the_relay_sends_nothing_after_the_stop`
  sets the order of the steps itself, so it does not need luck to meet a race.
- Tests: `src-tauri/tests/wall.rs` runs the real binary with a stand-in `claude` that
  records its account, arguments, directory and prompt, and reads all that it could read.
  `scripts/e2e/folders.mjs` drives the window. Not tested: a real sign-in, and the calendar
  part on a Mac ([open-risks.md](docs/open-risks.md)).
- **A move and the audio** (new fact: D108 deletes only a file that a job record names).
  - A move takes the files of the meeting with it, and writes the new place of the audio into
    the job record. Before, *Keep audio* did not find the audio of a meeting that had moved.
  - Core says that a job is complete, and moves the audio beside the meeting after that. A move
    to a folder in that moment left the audio behind. Margin now waits until core has moved the
    audio, for 2 minutes at most. After that, an error of core holds up nothing.
- **Notes that changed in two places** (new fact: Margin removed the draft when the notes in
  the file had changed too). Options: the draft wins, the file wins, or both stay. Pick: **both
  stay**. The lines of the draft that are not in the file go to the end of the notes. The same
  holds for a job that failed. Cost: a line that you deleted in the other app can come back.

### D113. Claude reads one folder through an MCP server inside Margin
- New fact: the owner copies meetings into Claude by hand. Claude must read them itself. One
  Margin holds work and personal meetings, and a meeting of one folder must never reach the
  account of the other. The MCP snippet of D107 was a manual step, and the server that it
  started has no wall.
- **Which server.** Options: (a) the server of the minutes project (`npx minutes-mcp`) with
  `MEETINGS_DIR` set to one folder, (b) a server inside Margin, (c) a helper program or a
  desktop extension of its own.
  - Pick: **(b)**, `margin --mcp --connection <id>`. (a) needs Node. It has tools that Margin
    cannot limit, it does not know the folders or the accounts, and one entry is the same for
    every account. (c) is a second program to build, sign and update.
  - The server reads only. It opens no window and no port, starts no program, takes no lock
    of the app and writes no meeting file. It writes the time of the last read in
    `mcp-reads/` in Margin's folder.
  - It has three tools: `list_meetings`, `search_meetings` and `read_meeting`. Search is the
    search of the app (D93). A long meeting comes in parts of 20,000 characters, because
    Claude Code limits the answer of a tool.
- **Protocol.** MCP 2026-07-28 has no handshake: each request names its version. Claude
  programs from before that revision start with `initialize`. The server answers both.
  Options: the `rmcp` crate, or the small JSON-RPC part by hand. Pick: by hand, because a
  crate adds packages to `Cargo.lock`. Tested with the MCP Inspector 2.18.0 in both forms.
- **A connection** is one folder and one Claude program, with a random id. Its record is in
  `folders.json`, with the account that the folder had at that moment. The record is the
  permission, not the entry in Claude's settings. Each call checks:
  - The record is there, and the folder still has that account. Another account, *No Claude*,
    *Delete folder* and *Disconnect* end the connection, and it does not come back.
  - The wall gives a grant for the folder (`wall::for_folder`), so its link and hard-link
    checks apply.
  - The id is not in another Claude config that Margin knows. These are the config folders in
    the list of accounts, and each place where Claude Desktop can keep its settings. A copied
    config folder, an import from Claude Desktop, or one settings file that two accounts share
    would give the folder to another account. Margin looks for the id in the text of the file,
    so the form of the entry does not matter.
  - For Claude Code: `.claude.json` of the config folder does not name another person. The
    field is not documented, so it can only refuse. A file that cannot be read refuses too.
  - Each meeting is a normal file below the folder with one name. A meeting that waits to move
    out counts as gone. A meeting with `sensitivity: restricted` is left out (below).
  - An id from Claude is never made into a path. It is compared with the names of the files
    that passed, letter for letter.
  - A refusal is one sentence that names no folder, file or title.
- **Claude Code.** Margin runs `claude mcp add --scope user` with the config folder of the
  folder's account, and checks the sign-in first.
- **Claude Desktop.** Options: (a) a desktop extension (`.mcpb`), (b) its config file. Pick:
  **(b)**. Margin can remove its entry again. It changes one member and keeps every other
  byte, writes the file in one step and keeps a copy. It refuses a file that is not valid
  JSON.
  - Margin cannot see which account Claude Desktop uses. The window says so, and the user
    confirms.
  - Claude Desktop has one sign-in at a time. So Margin refuses a second folder there that has
    another account. Two folders with one account are fine.
  - Claude Desktop writes the same file. Margin writes its new file first, looks if the old
    one is still the same, and then renames. When it changed, Margin starts again. It waits
    50 ms before the look, so that a save on its way lands first. A short window stays
    between the look and the rename. The file has no lock that both programs know.
- **Dead ids.** The list of ids that ended is in `mcp-dead/`, not in `folders.json`. An old
  `folders.json` from a backup or a sync then gives no id its access back. Options for a
  Reset: delete the list, or keep it. Pick: keep it, with one more line that ends every
  connection from before the Reset. A Reset can meet a lost `folders.json`, and then Margin
  does not know the ids. The Reset also adds each id that it finds in the text of the file,
  because the time alone is not sure when the clock changed. *Disconnect* adds the id before it
  looks for the record.
- **Restricted meetings.** `sensitivity: restricted` in the frontmatter is core's mark for a
  meeting that agent programs must not get. Options: only the server respects it, or every
  way to Claude does. Pick: every way, with folders and without.
  - No summary, no title and no answer in Ask from Claude. *Summarize* says why. Ollama on
    this computer is allowed, and a cloud model or another computer is not.
  - Ask gives Claude a whole directory, and Margin cannot hold back one file of it. So one
    restricted meeting stops Ask for its folder, or for all meetings when there are no folders.
    Claude can also read hidden files, such as the `.trash` of Obsidian, so Margin looks there
    too. A rule for the CLI that denies hidden directories was not used, because no test with
    the stand-in can show that the real CLI keeps to it.
    The message names the meeting. The other option was a copy of the folder without it.
    That is a second place with meeting text, which a move must then follow.
  - A value that nobody knows counts as restricted. So does a header that Margin cannot
    read and that has the word in it.
- **The old `minutes` entry** reads every meeting with no checks. Margin names it and removes
  it only on a yes. The snippet in Settings → Integrations is gone.
- **Windows.** The installer build uses the path of `margin.exe`. A program from outside
  cannot start a Store package by its path, so the Store build shows no button. It needs an
  app execution alias in the package manifest, which leaves the package identity as it is:

  ```xml
  <!-- On <Package>: xmlns:uap3=".../uap/windows10/3" and xmlns:desktop=".../desktop/windows10" -->
  <Extensions>  <!-- inside <Application> -->
    <uap3:Extension Category="windows.appExecutionAlias" Executable="margin.exe"
                    EntryPoint="Windows.FullTrustApplication">
      <uap3:AppExecutionAlias>
        <desktop:ExecutionAlias Alias="marginnotes.exe" />
      </uap3:AppExecutionAlias>
    </uap3:Extension>
  </Extensions>
  ```

  The entry would then start `%LOCALAPPDATA%\Microsoft\WindowsApps\marginnotes.exe`. Not
  tested: that a program of the windowed subsystem gets the input and output of Claude
  through an alias.
- **Not done.** claude.ai on the web and on the phone cannot reach a server on this computer.
- Cost: the folders limit this server, not the computer. A program that runs as the user, such
  as a Claude Code session that may run commands, can still read the meeting files.
- An independent review attacked this: two accounts in one Claude Desktop, ids that came back,
  copies of the entry that Margin did not see, and a lost save of Claude Desktop. Its tests are
  `src-tauri/tests/mcp_attacks.rs`. A third review found a config folder that only one of two
  lists had, and ids that a Reset and *Disconnect* did not end. Its tests are
  `src-tauri/tests/mcp_attacks_3.rs`.
- Tests: `src-tauri/tests/mcp.rs` (the server and its wall), `src-tauri/tests/mcp_connect.rs`
  (the entries, with a stand-in `claude`) and `scripts/e2e/connect.mjs` (the window). Not
  tested: a real Claude Code and a real Claude Desktop ([open-risks.md](docs/open-risks.md)).

## One model in memory (0.0.13)

### D114. One copy of the model at a time: one piece for each decode group, and the worker goes first
- New fact against D102: the model is in the app from the first rolling piece until Stop, about
  2 GB for large-v3-turbo. Stop waited 20 s for the piece in progress, and then queued the
  job. The worker loaded the model while the app still held it. A recording that started
  while the worker ran did the same. In 12 of 26 real meetings the worker started 20 s or
  more after Stop, which fits the first case. A person with a 16 GB MacBook Air complained
  about memory.
- A smaller model is not the answer now. Its results on Hindi are not clear.
- Core v0.34.2 has no way to stop a call that runs. It installs its own abort callback in
  whisper for its watchdog, and no public function takes one. To kill a thread is not safe.
  But Whisper decodes each group of up to 30 s on its own, with no state from the group
  before (`decode_groups_reporting`).
- Options at Stop:
  - (a) Keep the wait of 20 s and then start the worker. Two copies.
  - (b) Wait for the whole piece of about 2 minutes, however long. One copy. The person waits
    at Stop, and the work is the same as in the worker.
  - (c) Stop the piece and drop it. It needs a change in core, and it loses finished work.
  - (d) Make each piece one decode group, and stop after the group that runs. One copy, and
    no finished work is lost. The words are the same, because core accepts a span only when
    its groups are the groups of the whole stem.
- Pick: **(d)**. The thread still waits for about 2 minutes of audio, and then gives core one
  span for each group (`piece_cut::split`). D102's cuts and its acceptance rule do not
  change. D105 does not change.
- The order at Stop: the thread makes no new piece from the click. It finishes its piece,
  drops the model and releases the lock. Then the job is queued and the worker starts. The
  app says "Finishing the last minutes" while it waits.
- The limit stays at 20 s, and it now applies to one group. The worker cannot load the model
  before the app releases it, so a wait for the group costs no time. A job that goes on
  without the group must do the group again. In one run of 16 pieces on the M4 (synthetic
  speech, large-v3-turbo), a piece took 3.5 to 8.8 s of compute, 4.4 s at the median. So 20 s
  is more than twice the longest one. The limit only ends a wait for a call that hangs or
  runs very slowly. Then the job is queued without that piece, and the worker waits for the
  lock. Core's watchdog ends a call with no progress after 20 minutes. The worker waits 25
  minutes at most. After that the app hangs where no watchdog helps, so the worker goes on
  without the lock: a second copy of the model is better than a meeting that never comes.
- The lock: `state/model.lock` and `state/model.want` (`modellock.rs`), advisory file locks.
  The system frees them when a process ends, so a crash or a Quit needs no cleanup.
- Who goes first: the worker. The person waits for it, and rolling transcription only saves
  time later. Rolling gives up the model between two pieces and waits. So a new recording
  during a long transcription falls behind with its rolling text and catches up after. The
  recording never waits and loses no audio. The other choice, the worker waits for the end of
  the new recording, would hold the last meeting back for as long as the meeting runs.
- A crash or a Quit while Stop waits: the audio is still the current capture, as before. The
  next Start moves it to `failed-captures`. The wait is now shorter.
- The live transcript model (small) has no lock. Core frees it when the capture ends, before
  the worker starts.
- Also: `margin --version` and `margin --help` started a second full copy of the app on the
  real data. They now print and end before Margin touches a file (`launch.rs`). An unknown
  option starts the app, as before. macOS, Windows, an updater or a debugger can pass
  arguments of their own, and no list of them is complete. An app that does not start is
  worse than an option with no effect. A new mode that reads its own arguments goes into
  `launch::MODES`.
- Measured on 2026-12-24 on a MacBook Air M4 (16 GB): `margin --dev serve` in a sandbox, with
  synthetic calls in English and Hindi, large-v3-turbo, and the small live model from core's
  sidecar (a change for this measurement only, because a simulated capture has no sidecar).
  Release builds with debug assertions. The memory is the physical footprint of the app and
  the worker together, sampled each 0.5 s from Start to ready. The window and its web views
  are not in it. Stop was clicked 2 s after rolling transcription started to load the model.

  | Case | Peak memory, before → after | Stop returns, before → after | Transcript ready after Stop, before → after |
  |---|---|---|---|
  | 2-minute batch, the old piece ends within 20 s (2 runs each) | 2.1 to 2.2 → 2.1 GB | 15 s → 3 to 5 s | 26 and 28 s → 20 and 34 s |
  | 2-minute batch, the old piece runs past 20 s (1 run each, busy Mac) | 3.75 → 2.28 GB | 20 s → 4 s | 64 → 21 s |
  | 7-minute batch (2 runs each) | 3.8 → 2.2 to 2.3 GB | 20 s → 4 to 6 s | 149 and 169 s → 68 and 95 s |

  - Before is `ui-final` (a04eae6). After is this change.
  - In the old build, the worker loaded the model while the app held it, and the app's work
    on that piece (37 to 129 s of compute) was lost: core was offered 0 pieces.
  - In the new build, core was offered 1 piece in each run and accepted 1.
  - The batch of 7 minutes is a setting of debug builds (`MARGIN_ROLLING_PIECE_SECS`). It
    stands for a piece on a sparse stem or on a slow Mac.
  - Another build ran on the Mac during a part of some runs, so the times move. The memory
    did not. Where the old piece ended in time, the two builds did not differ in the time to
    the transcript in these runs.
- Not measured: a real call, a signed build, the memory with the window open, and Apple
  Speech as the live transcript.
- Checked: `cargo test` (257 passed, 4 ignored). The order tests use a fake transcriber and
  the real locks: a piece that ends in time, one that does not, Stop during the first load,
  Stop with no piece, a recording that starts while the worker runs, a worker that asks while
  a piece runs, an idle thread, a dropped session, and a process that dies with the lock.
  The end-to-end pass: 100 of 100, and the meeting with rolling pieces had the same 183
  words as a normal run of the same call.

### D116. Whisper on Windows waits for its threads with OpenMP
- New fact: on a GitHub Windows runner (four cores, no graphics card), a Whisper call in the
  processing worker took about 15 times longer than one in the app. The worker has no
  handicap of its own: `processing.rs` and `win.rs` set no priority, no power mode and no
  limit on threads for it.
- The cause: whisper.cpp splits each step over 8 threads, or one for each core on a smaller
  PC. The threads wait for each other after each step. `whisper-rs-sys` builds whisper.cpp
  without OpenMP, and then a thread that waits spins and never gives up its core
  (`ggml_barrier`). When every core has a Whisper thread, one other busy program takes the
  core of one thread, and all the others spin until it comes back.
- The voice detector (Silero) runs on the CPU with the same threads, also when Whisper uses
  the graphics card.
- Options:
  - (a) A higher priority for the worker. It takes the time from the call or the browser that
    the person uses.
  - (b) Fewer threads. The number is in core. The voice detector has its own number, so it
    keeps the fault on a PC with four cores.
  - (c) The OpenMP feature of `whisper-rs`. A thread that waits sleeps after a short time.
- Pick: **(c)**, on Windows only. `Cargo.toml` turns on the feature. The app ships Microsoft's
  OpenMP runtime, `vcomp140.dll`, beside `margin.exe`.
- Measured on 2026-12-25 on the owner's laptop, on 8 of its 16 logical cores, with the model
  `base`, no graphics card and 6 s of speech. One run each. Whisper seconds:

  | Other busy threads | Before, 8 threads | (b), 4 threads | (c), 8 threads |
  |---|---|---|---|
  | 0 | 1.95 | 2.32 | 2.05 |
  | 1 | over 17 | 2.9 | 2.3 |
  | 2 | over 17 | 2.8 | 2.7 |
  | 4 | not measured | not measured | 3.5 |

  "Over 17" is a run that a limit of 20 s ended. An earlier run of the same case took 17.2 s
  with one busy thread.
- On the GitHub runner, the same end-to-end pass: 6.3 s of audio in the worker took 43.7 s
  before and 4.3 s after. What kept the runner busy after Stop is not known.
- With the graphics card and `large-v3-turbo`, the 6 s took 0.79 s in both builds, and 1.1 to
  1.2 s with four busy threads. So the change costs nothing there.
- What stays: with a busy thread on every core, Whisper is still many times slower. A run of
  the same 6 s did not end in 25 s.
- The first call on the graphics card is a different fault. An NVIDIA driver compiles the
  Whisper shaders at the first call, on the CPU, and writes them to its cache only when the
  process ends. The app stays open, so the first worker compiles them again. With
  `large-v3-turbo` and 6 s of speech, the first call took 13 to 17 s with an empty cache, also
  while another process that had compiled them was open. It took 0.7 to 1.4 s after one
  process had ended. A clip that needed other shaders took 3.4 s for 2.5 s of audio.
- A short process that warms up the shaders after a model download was considered, and it is
  not built. It is not a small change:
  - The voice detector of core drops silence before Whisper decodes it. So the process must
    call Whisper on its own, with a copy of core's settings. A copy that differs can compile
    other shaders.
  - It needs a record of the driver, the model and the Margin version, to know when to run.
  - It needs its own order with the model lock (D114), and it must end when a recording starts.
    An end before the last step writes no cache.
  - It does not remove the wait for a clip that needs other shaders.
- The wait comes back only when the driver drops its cache, for example after a driver update.
- macOS, by reading: the worker has the normal priority there too, with no `nice` and no QoS
  class. Only the rolling thread has the utility class. The same barrier is in the Mac build,
  but Whisper runs on the graphics chip through Metal, and only the voice detector uses it. The
  Mac build does not change. Not measured on a Mac with every core busy.

## Recordings from outside Margin

### D108. Add a recording, Notes, and a folder for phone recordings
- New fact: Margin cannot open an audio file. The owner wants to record on an iPhone or an
  Android phone and have the recording in Margin, before there is a phone app. minutes-core
  can process a file, and its `watch.rs` watches a folder.

**Add a recording**
- Pick: drop files on the window, or choose *Add a recording* on Home, in the menu of the
  Record button, in the menu bar (the notification area on Windows) and in the File menu
  (⌘O). `added.rs` copies each file and queues a normal job, so progress, failure, retry and
  the meeting file are the ones that exist.
- The original is opened for reading only. Core has `enqueue_preserved_capture_job`, which
  makes a hard link where it can. A link is the same file: core then sets its mode, and a
  later change through one name changes both. So Margin makes a real copy.
- What decodes without ffmpeg, which a clean computer does not have. Measured on 2026-12-24
  with core's own decoder in the debug build, on a Windows 11 PC with no ffmpeg, from 35 s
  of made speech:

  | Works | Does not work |
  |---|---|
  | m4a with AAC-LC (header at the end, at the start, and in parts), mp3, raw AAC, WAV | Opus (`.opus`, `.ogg`, `.oga`: the voice notes of messaging apps), Apple Lossless in m4a |

  The decoder is Rust code (Symphonia) in core, and it is the same on macOS. That is from the
  source and not measured on a Mac. The ADPCM and mu-law kinds of WAV do not work, also with
  ffmpeg, because core reads every WAV itself.
- `audiofile.rs` reads the header before the copy. A file that cannot work gets a sentence
  with the reason and a way out, not a failed job some minutes later. Opus is the
  exception: Margin reads it itself (below), because voice notes are common.
- The copy is stored as a WAV (see *Compressed files* below). Only a codec that needs ffmpeg
  keeps its own type, `.m4a` or `.ogg`, for core to read.
- The date: the metadata of the file (`mvhd` in m4a, `bext` in WAV), then a date in the file
  name, then the time of the file. The name comes before the time of the file, because a
  download or a sync can change that time. With a day and no time in the name, the date is
  noon of that day.
- The title: the file name when it has a word that no recorder writes. "New Recording 12"
  and "PTT-20261224-WA0003" have none, so the content gives the title, as in D59. The
  words are a list. A recorder in a language that is not in the list gives its name as the
  title. An iPhone names a memo after a street, which looks like a title too.
- The same recording again: the list `state/added/added.json` has the SHA-256 of each copy. Margin
  says so and opens the first one. When the user deleted that meeting, it is added again.
  `sha2` is a new direct dependency. It was in the lock already, for minutes-core. The
  standard library has no hash that is safe to keep in a file.
- Quit in the middle: the entry in that file comes before the job, and it has the id of the
  job already. At launch, `recover` finishes an add that has its complete copy, and forgets
  the others.
- Limits: over 4 hours is refused, because core refuses it. Over 2 hours has no speaker
  separation, which is core's limit too.
- *Keep audio*: core deletes WAV and MOV only, and counts from the date of the recording.
  `keepaudio.rs` adds the other types, and counts from the later of that date and the day
  that the file came to Margin. Without it, a recording of last month would lose its audio
  when its transcript is ready. *After the review* below says which files stay.

**Compressed files** (new fact, measured on a Mac on 2026-12-24)
- The table above measured core's decoder, not the app. Without ffmpeg, core decodes m4a,
  mp3, AAC and Vorbis in a worker process. It starts that worker only from a binary that is
  named `minutes` or `minutes-app`. Margin's binary is `margin`, so on a computer with no
  ffmpeg each of these files failed: "no Minutes binary was found next to this process".
- Options: put a second binary with that name in the app, ask upstream and wait, or decode in
  Margin. Pick: decode in Margin, before the job, as for Opus. Upstream also gets the request
  (UPSTREAM-PATCHES.md #33).
- On macOS `decode.rs` uses `afconvert`, which is part of macOS. So Apple Lossless works on a
  Mac, and ffmpeg is not needed for it. `--mix` is necessary: `-c 1` alone drops the second
  channel.
- Windows, and a file that `afconvert` refuses or gives only a part of, use Symphonia. It is in the lock for
  minutes-core, and it is now a direct dependency.
- Apple Lossless on Windows (new fact, 2026-12-25): Symphonia has a decoder for it, which core
  leaves out. Its feature `alac` adds one crate, `symphonia-codec-alac`, with the same license
  (MPL-2.0) as the other parts. An iPhone records Voice Memos in this format when its setting
  *Audio Quality* is *Lossless*. So Margin reads it on both systems, with no ffmpeg. The
  decoder asks for the memory of one packet at the start, and the file says how large that is.
  Margin checks the number first.
- Costs: the stored copy is a WAV, about 115 MB for each hour. *Keep audio* deletes it like
  other WAV files. Symphonia keeps the 0.3 s of silence that an AAC encoder adds.
- When ffmpeg is installed, core uses it to resample each WAV, also the recordings that
  Margin makes. Not changed.

**Opus voice notes**
- Options to read them: ship ffmpeg (large, and it has its own license terms), say that the
  user must install it, or add an Opus decoder. Pick: a decoder. `opusfile.rs` turns the
  copy into a 16 kHz mono 16-bit WAV, the form of Margin's own recordings, before the job.
  The original stays. The identity of the recording stays the content of the original.
- The decoder, compared on 2026-12-24 on speech of Windows that libopus encoded in six ways
  (speech, hybrid and music modes, mono and stereo), with 60,000 damaged packets for each:

  | Decoder | For | Against |
  |---|---|---|
  | `ropus` 0.14 (Rust port of libopus, BSD-3) | Same sound as libopus. No damaged packet stopped it. Fast. Little `unsafe` code. New release on 2026-12-22. | Young (April 2026), one author. |
  | `opus-rs` 0.1.42 (Rust, BSD-3) | Fast, many releases. | Much `unsafe` code. Its own issue list has a test vector of the Opus standard that fails. |
  | `opus-decoder` 0.1.1 (Rust, MIT or Apache 2.0) | No `unsafe` code. | A panic on 2 damaged packets. At least 50 times slower in hybrid and music modes. No release since March. |
  | `opusic-sys` 0.7.9 with `opus` (libopus in C, BSD-3) | The reference code, well tested. | A second CMake build. Its build failed in a folder with a long path. |

  Pick: `ropus`. It needs no tool but Rust, so it builds the same on Windows and macOS. It
  adds `ropus`, `wide` and `safe_arch` to the lock. A panic in it loses one packet and not
  the app. If it stops being kept up, `opusic-sys` is the fall back: the change is small.
- Margin reads the Ogg pages itself, about 100 lines. The `ogg` crate was not used, because
  it stops at a chained file that reuses a stream number, and Margin must keep the good part
  of a damaged file.
- What it does: it removes the samples that the encoder adds at the start and at the end,
  applies the output gain of the header, mixes stereo to mono, and reads each stream of a
  chained file. The decoder gives 16 kHz by itself, so there is no resampling step. A page
  that is cut or damaged is left out, and up to 60 s of silence keeps the later words at
  their times. A file with more than two channels is refused.
- Measured on 2026-12-24 on the Windows PC, in release builds. The program grows by about
  430 KB. A voice note of 30 minutes takes 3 s and 5 MB of memory. On 19 s of speech the
  WAV agrees with the decode of libopus (correlation 1.000) and has the length of the
  source to the sample.
- Costs: a WAV is about 115 MB for each hour, more than the voice note. *Keep audio*
  deletes it like other WAV files. BSD-3 asks for its copyright text with the program. The
  file of third-party notices has it (D115).
- Ogg Vorbis: core's own decoder reads it, with no ffmpeg. Checked with one file of speech.

**Notes**
- Pick: an added recording under 3 minutes becomes core's memo type, and the app calls it a
  Note. It has no speaker separation. The page shows the words with no times and no
  speakers, and the action items. The summary is closed. The list says "Note".
- Why the length decides and not the number of voices: only speaker separation counts
  voices. It is the step that finds people who are not there, and a memo is where that
  hurts. Core's watcher has the same rule, with 2 minutes. Two people in a talk of 2 minutes
  become a Note by mistake.
- So *More → Turn into a meeting* makes a new meeting from a copy of the audio, with the title
  of the Note. The Note is never touched: its text, its notes and its audio stay. The first
  design ran the job of the Note again, so core wrote the same file, and Margin put the text of
  the user back. New fact: two reviews lost text that way, in a run that failed, in one with no
  speech, and in text written during the run. Core decides when it writes, so no code around
  it closes each gap.
- The two pages have a link to each other. The page of the meeting says *Made from your note*
  and has one action, *Move the note to the Trash*. A second click opens the meeting that is
  there, or its job. The link is the id of the job (`from-<job of the Note>`), so no file
  format changes. Costs: the notes of the Note are not in the meeting, there are two files
  until the user moves one, and a Reset or a rename of a file ends the link.
- The audio is a real copy, not a link. Core sets the mode of the file, and *Keep audio*
  counts from its time. On APFS a copy takes no space.
- A recording that Margin makes itself is a meeting, also when it is short. Not changed.
- The file format is core's. A Note is in the `memos` folder, where core puts a memo.

**Phone recordings**
- Pick: Settings → *Phone recordings*, off by default. The user chooses a folder. Margin
  looks at it every 10 seconds while it runs and is not recording. It adds a file when two
  looks find the same size and time.
- Options: core's watcher, or a small one in Margin. Core's moves each file to `processed/`
  or `failed/`, and in a cloud folder it moves on the phone too. It runs the pipeline next
  to the job queue, with no progress and no retry. It cannot be stopped. It adds the files
  that were there before. Pick: `inbox.rs`, which only reads. Core did not change.
- Files from before the switch: nothing turns on until the user answers a question that has
  their number. The backend asks, so no page can skip it.
- Once only: by name, size and time together, which needs no reading, then by content. A meeting that
  the user deleted does not come back from the folder.
- A file that is only in the cloud: reading it makes the service download it. Margin reads
  only the files that it will add. When that fails, it tries again after 5 minutes. New fact
  (2026-12-25, a folder of the Windows Cloud Files API with no service behind it): the first
  read is the one of the header, and its error counted as a refusal. A download changes no
  time and no size, so the file was never added. An error of the disk is now never a refusal.
- A folder inside the meetings folder is refused, because Margin would add its own audio.
- Setup text: the iPhone steps are from Apple's guide ("Export a Voice Memos recording to
  Files on iPhone"), and the Android steps are from Google's help ("Upload files & folders to
  Google Drive"), both read on 2026-12-24. No official page shows *Share → Drive* on Android,
  so the text says only that many recorders can do it.
- Tested on a Mac on 2026-12-24 with made speech: `scripts/e2e/add-recording.mjs` to the end,
  and m4a, mp3, WAV, Ogg Opus and Apple Lossless with no ffmpeg.
- Tested on the Windows PC on 2026-12-25, debug build, with speech of the Windows voices and no
  ffmpeg: m4a, mp3, WAV, Ogg Opus, Apple Lossless and raw AAC of 35 s, and AAC and Apple
  Lossless of 193 s. Each one had all the words, the right date and title, and the original
  kept its bytes and its times. A meetings folder and a source with Hindi names, and with a
  path over 260 characters, work too.
- Not tested: a real phone, a real cloud service with files that are not downloaded, and the
  drop in the real window.

**After the review** (new fact: an independent review of 2026-12-24 made each of these happen)
- The rule for each choice: when Margin is not sure, it keeps the file. It never deletes what
  it did not make, and it never loses a recording silently.
- *Keep audio* deleted files that it had to keep. Now only the audio file that the record of a
  complete job names goes, with its two stems. A move in Margin updates the record (D107). A
  file of another program stays, also one with the name of the meeting, and a `.mov` always
  stays. The audio of a job that is not complete stays, and everything stays while the list of
  added recordings cannot be read. The days count from the date of the meeting only when the
  record has a moment of Stop, else from the later of that date and the time of the file. Cost:
  a meeting that was renamed or moved in another app, another meetings folder, and the meetings
  from before a Reset keep their audio for ever, because no record names it.
- Core wrote over a sound file: it looks for a free name for the `.md` only. When a note was
  deleted in Obsidian and its sound stayed, the next meeting with that name took its place.
  This was so for Margin's own recordings too. Now `nooverwrite.rs` runs in the worker before
  core moves the audio, and the old file becomes "name (kept 1).wav". When that fails, the job
  fails and nothing is written over. Upstream gets the request (UPSTREAM-PATCHES.md #34).
- A run that writes a meeting file again, after a failure or a crash, first leaves a hidden
  copy beside it, because the user can have written in the file. The copy goes to the Trash
  with the meeting.
- A job record that a power cut damaged: when the audio still waits in `state/jobs/`, Margin
  queues it again at launch and says so.
- In a debug build with `MARGIN_HOME`, the Trash is a folder in the sandbox (`trashcan.rs`).
- A damaged spot dropped the rest of the recording: `afconvert` stops there and reports no
  error, and Margin's loop over Symphonia stopped too. Now Symphonia goes on, and silence
  takes the place of a packet that cannot be read. On macOS Symphonia runs when the result
  of `afconvert` is shorter than the file says, and the longer one is kept. When more than
  5 s are missing (or more than a tenth of a short recording), Margin adds what there is and
  says how much is missing: in the window, in a notification for a phone recording, and in
  the meeting.
  Options: refuse such a file, or add it and say so. Pick: add it. It can be the only copy.
- Limits: normal files only, because a named pipe blocked every add and Reset. 8 GB for a
  source, 10 minutes for each decoder, and the 4 hours count for what a decoder writes, not
  only for what the header says. The system stops `afconvert` at the limit (`RLIMIT_FSIZE`).
  An Ogg file can hold false pages for twice its size at most. The Opus and the Symphonia
  path are the same on both systems.
- A panic in a decoder is a refusal of that file. The thread of the phone folder goes on. The
  table sizes in the header of an m4a are checked before Symphonia asks for memory, because
  a program that gets no memory ends, and no guard helps.
- A WAV: Margin counts the sound that is there (`wavfile.rs`) and writes true lengths into its
  own copy. So a WAV with no length in its header works, also when the header says too little,
  and a WAV that was cut is added with the same message. Then the reader of core must open the
  copy, or the file is refused. An mp3 with one bit rate says its length by its size, and an
  m4a in parts by a box in its header, when it has one. Raw AAC: Margin reads the frames itself (`adts.rs`), because Symphonia's
  reader takes the MPEG-4 header only.
- The phone folder did not see a new file with the size and time of another one, or with the
  name and size of one that the user did not want. Now a file is known by its name, size and
  time together, and content decides when one differs. A file that was refused is tried again
  when it changed. For the files that the user did not want, Margin keeps a print of 16 places
  in each file, because a full hash of a folder reads all of it. A file that is only in the
  cloud at that moment gets no print, because reading makes the service download it. When such
  a file has a new time later, Margin cannot compare. Settings then names it, and Margin does
  not add it.
- The list of added recordings has a copy, `state/added-copy.json`. A damaged list is set
  aside and the copy takes its place. With both damaged, Margin starts a new list, turns the
  phone folder off and says so. The switch then asks about the files that are there. The
  meeting files cannot give the list back, because they do not have the hash of the source,
  and the file format does not change for this.
- Two Margin processes: a file lock for the list, `state/added.lock`. Reset holds it and does
  not delete it. The app lock of D107 keeps a second app out. The developer CLI and the QA
  bridge do not take that one, so the list needs its own.
- Core's `enqueue_capture_job` makes the id itself, so a crash after it left a job that the
  list did not know. Margin writes the same job record with an id from the list. A test
  compares the record with core's.
- A time in a file name with `Z` or an offset (`20261201T103122Z`) is read in that zone.

**With folders** (D107)
- An added file, a Note and a phone recording start in *Not sorted*, so no Claude account
  reads them. Their job has an empty calendar event. Without it, core looks up an event at the
  date of the file, which can be a guess, and a rule could then send the file to an account.
- *Turn into a meeting* puts the new meeting in the folder of the Note, also when the Note is
  in *Not sorted* or *Hidden*, or moves while the job runs. No rule decides.
- A Note with `sensitivity: restricted` gives a meeting with the same mark, because it has the
  same words. Until the mark is in the file, Claude does not get the meeting, and Ask refuses
  the folder where it is. When the mark cannot be written, the meeting stays in *Not sorted*
  with no summary.

## Calendars (0.0.13)

### D118. Calendars from any provider, on both systems, and a calendar can choose the folder
- New facts: the owner wants the offer to record on Windows too, where Margin had no calendar.
  The owner uses several calendars, accounts and providers at the same time. D67 read only the
  calendars of the Mac, through core.
- **A source** (`src-tauri/src/calendar/`) is one place with calendars: the calendars of this Mac,
  a private calendar link, or a Google account. Each source gives the same thing, a list of
  events. The offer, the title and the folder do not know where an event comes from. Microsoft
  sign-in comes later as one more kind.
- **How to read a calendar.** Options: (a) private links (ICS), (b) sign-in with each provider,
  (c) CalDAV, (d) a server of the publisher in between.
  - Pick: **(a) and (b)**. A link works with every provider and needs no permission from
    Google. A sign-in is easier, says who declined, and works in some companies that switch links
    off. (c) needs an app password at most providers. (d) breaks the rule that the
    publisher never sees user data.
- **The switch** *Start notes from my calendar* moved to its own page, Settings → Calendar. While
  it is off, Margin asks nobody and keeps no events. The switch no longer asks macOS. Adding the
  calendars of the Mac asks. A user who had the switch on keeps those calendars.
- **Secrets.** A link and the refresh key of an account are only in the Keychain or the Credential
  Manager. `keyring` 4 tells an app to use `keyring-core` with the store of each system, so
  Margin does that. The `keyring` crate itself adds a D-Bus client to `Cargo.lock`.
  - The type `Secret` cannot print itself and cannot become JSON. No error of the network or of
    the store goes to a log, because it can hold the secret. The HTTP library never writes to the
    log, whatever `MARGIN_LOG` says.
  - A feed can name its own address in a title or a UID. Margin blanks each text that holds a
    secret part of the link before it saves an event.
  - On Windows an entry is for this PC only. The default would copy it to the other PCs of a
    company account.
  - A sandbox, the developer CLI and the tests keep secrets in memory.
- **Requests** (`net.rs`). Only `https` and only public addresses, checked for the first address,
  for each of at most 3 redirects, and for the address that the name leads to. That last check
  uses the same addresses as the connection. No proxy, 40 s and 25 MB for a feed.
  - Every 5 minutes, after a wake and when Settings opens. After an error 10, 20, 40 and 60
    minutes. A provider that asks for fewer requests decides itself, and Settings does not bring
    that forward.
  - One wrong answer is no news: the notification for a link comes after the second. An account
    that ended says so at once. Each comes once, also over a restart.
- **The cache** has yesterday and the next 7 days, in `state/calendars/`. A file is read again on a
  new day, because the 7 days moved. It is private to the user (mode 0600).
- **ICS** (`ics.rs`). `calcard` 0.3.14 reads the properties, the time zones with their Windows
  names, and the repeat rules. Two things are Margin's own, because `calcard` gives wrong days
  for real feeds: it compares UNTIL (UTC) with a local time, so a zone east of London loses the
  last day, and it finds an exception by SEQUENCE and not by UID. So Margin expands each rule in
  local time and applies EXDATE, RECURRENCE-ID and RDATE itself. `rrule` was not needed.
  - The file is cut in events before the parser sees it. An old event costs nothing, and a broken
    one hides no other. Each event is read behind a panic guard, with limits.
  - A rule for each minute or second is ignored. A meeting does not repeat like that.
- **Google sign-in** (`google.rs`) follows Google's page for desktop apps: the browser of the
  system, `127.0.0.1` with a free port, PKCE with S256, a random `state`, 5 minutes.
  - Scopes: `calendar.events.readonly` and `calendar.calendarlist.readonly`. Google also has
    `calendar.events.owned.readonly`, which is narrower. It cannot read a calendar that somebody
    shared, such as a team calendar, so the choice of a calendar would be empty for those.
  - No profile scope. The id of the main calendar is the address of the account. It is the label,
    and it finds an account that is there already.
  - Events: a full list for 9 days and not `syncToken`. A token cannot go with a time limit, and
    with `updatedMin` an event that moved out of the 7 days would stay. The two times are whole
    days, so the ETag of Google can answer "nothing changed".
  - A tick is on for the calendars that the user owns. A calendar of a colleague would offer the
    meetings of the colleague.
  - The client id and secret come from the build. A repository that is public must not have them,
    also when Google says that the secret of a desktop app is not one.
  - *Remove* deletes the key and the events on this computer. It does not revoke. Google revokes
    the whole app, so a revoke would also sign out Margin on the user's other computer. Beside
    *Remove* is a link to Google's page of connected apps, which ends the access everywhere.
    Margin revokes nothing in any other case either: not after a half sign-in, not after a second
    sign-in to one account, and not at a Reset.
- **One meeting in two calendars** has the same start and end, and the same UID, call link or
  title. It shows once and is offered once. The copies add up their people and calendars.
- **Only a click sorts a meeting.** Three reviews found recordings by hand that took the folder of
  an event nearby: a private call at the time of a work meeting, an event that Margin could not
  read, a link that had stopped working, and an invitation from a stranger. Each fix closed one
  case. A guess from the time cannot know what the user records, and a wrong folder gives a
  private meeting to a work account. Options: (a) more checks on the guess, (b) no folder from a
  calendar at all, (c) a folder only after a click that names the event.
  - Pick: **(c)**. The user clicks *Record call* in the message for an event, within the time of that
    event. Then the choice of its calendar decides, or the invited people. Any doubt gives *Not
    sorted*.
  - A start by hand never sorts itself. The recording takes no title and no people from an event,
    and nothing of an event goes to Claude.
  - The live view and the finished meeting ask one quiet question: "Is this Weekly review? Record
    it as this meeting, in Work." One click gives the title, the people and the folder. With two
    or three events, each is a choice. With no click, nothing happens. The question ends with an
    answer, a dismissal, a move into a folder, or after a week.
  - Margin asks only when every calendar gave its whole answer in the last hour, and the event is
    on or starts within 10 minutes. An invitation that the user did not answer, and a time that
    shows as free, are choices beside a sure meeting. They are never the only one.
  - A title that the user typed stays. A yes then gives the people and the folder.
  - The question names the folder. When the folder of the calendar changed since, a yes does
    nothing and says so.
  - *Sort them now* in the dialog of a folder still sorts old meetings by who was invited. It is a
    click, and the message has *Undo*.
- **The folder.** For each calendar: a folder, *By who is invited* (D107) or *No folder*. The
  folder decides which Claude account reads a meeting. After the click, these still give *Not
  sorted*: two calendars that say different things, a calendar and the invited people that
  disagree, a folder that is gone, an event that is over, and a calendar that gave no whole answer,
  because it can have the same meeting with another folder.
  - An answer is not whole when an event could not be read, a feed was cut at a limit, a calendar
    of an account gave an error, or the last answer is older than an hour. Then Margin asks no
    question. A question with "maybe" was the other option, and none is better.
  - Margin keeps what the calendars said at Start in `drafts/<job>.event` until the meeting has
    its folder. Options were to ask the calendars again at the end. A link has only 7 days, and an
    event can change during the meeting.
  - An open question keeps its events in `state/meeting-questions.json` for a week at most.
- **Changed from D105:** Margin reads all calendars once, at Start and beside the recording. The
  job always gets an event, also with no pieces, so core reads no calendar any more
  (`calendar.enabled` is off in core's config).
  - After a start by hand, the event of the job has no title and no people. Core then uses none and
    looks for none. A yes during the recording cannot change the hints of pieces that are made
    already, and core refuses a piece with other hints. So the title and the people of a yes go
    into the file and decide the folder, and the decoder does not get the names. The title follows
    D96: it goes to core when no piece is made yet.
  - Fast gets no title in its hints (the fix of D105 in `hinttitle.rs`), and core makes hints from
    the title of the event too. So with Fast, the event of a clicked offer goes to core with its
    people and no title. The title goes into the file when the meeting is ready.
  - An added recording and a Note that becomes a meeting (D108) get the same empty event as a
    start by hand, from one function (`no_event`). They also follow the rule for Fast.
  - The hints of the pieces come from a copy of core's rule in place of the replay through the
    helper. New fact: core's lookup exists only on macOS and only for the calendars of the Mac. So
    the replay gives no names for a link, and nothing on Windows.
  - D105 refused a copy because it can drift. A test now compares it with core's own function for
    90 events with difficult names and titles, with and without a word list, and fails when a new
    core changes the rule. A miss makes a meeting slow and not wrong.
- **The offer** says the title and the time and has *Record call*. It never records by itself. The
  window gets the title, the time and an id. The people and the call link stay in the backend.
  A click records a call, on both systems (D104).
  - At most three offers at one time, with one notification. An offer ends with its event. A click
    after that starts a recording by hand.
  - `state/offered.json` has a hash of each offer for a day, so a restart does not offer it again.
- **Limits.** A feed can be broken or hostile. It has 10 s to be read, 5,000 events after the
  repeat rules, and 500 changes for one time zone, which all events of the zone share. Copies are
  found by key, so no event is compared with all the others.
- **Remove, Reset, Add and a new key** take one lock and check that the source is still there. So
  a request that ends late cannot bring back a link. A Reset says so when the Keychain refuses.
- **A calendar that is missing from one answer** keeps its tick and its folder, and is a doubt for
  a day.
- Costs:
  - A meeting that you record by hand needs one click for its folder.
  - After a yes during the recording, the transcript can spell a name of the event wrong.
  - The event is the one at Start. Before, it was the one at the first piece, about 2 minutes later.
  - A change in a calendar shows after 5 minutes, and later when the provider updates its feed
    slowly.
  - An Outlook link does not say who the owner is, so a declined meeting can still be offered.
- Tests: the unit tests of `src-tauri/src/calendar/`, with the attacks of the review in
  `attack_tests.rs`, and the passes `scripts/e2e/calendar.mjs` and `calendar-attack.mjs`. The first pass and each
  test with a secret look for the secret in every file of the sandbox and in the log at its most
  talkative level. Not tested: a real provider, the real Keychain and Credential Manager, and
  Windows ([open-risks.md](docs/open-risks.md)).

## Licenses

### D115. One file of third-party notices, made by a script
- New fact: the app ships code of other people, and its repository had only Margin's own
  LICENSE. BSD-3 (`ropus`), MIT, Apache-2.0 and others ask that their text goes with the
  program.
- Options: `cargo-about`, or a small script on `cargo metadata`. `cargo-about` reads Rust
  only, and Margin also ships JavaScript, fonts and native files. Pick:
  `scripts/third-party-notices.mjs`. It writes THIRD-PARTY-NOTICES.md for both systems, and
  the app has it as a resource. *Settings → About* opens it in a text editor.
- The script fails for a license outside its list: MIT, MIT-0, Apache-2.0, BSD-2-Clause,
  BSD-3-Clause, ISC, Zlib, 0BSD, Unlicense, CC0-1.0, BSL-1.0, Unicode-3.0, MPL-2.0,
  CDLA-Permissive-2.0 and OFL-1.1. MPL-2.0 (Symphonia and others) covers its own files only,
  and Margin changes none of them. A model can also be CC-BY-4.0.
- Two files of the Windows package are not open source: `DirectML.dll` and the Visual C++
  runtime. Microsoft lets an application ship them. The script names each one, so a new file
  with such terms does not pass by itself. DirectML's terms say that the software can collect
  information and send it to Microsoft. Not measured.
- `licenses/` holds the texts that no package has. A new version of ONNX Runtime, of NSIS or
  of the Vulkan loader needs its text there again. The script does not check that.
- The models are not in the app. Their names, licenses and links are in the file. The
  speaker embedding model (WeSpeaker, VoxCeleb) is CC BY 4.0.

## Warnings about lost audio (0.0.13)

### D117. Margin always says when a side is not recorded
- New fact: in a real call the headset went off, and core could not open the microphone
  again. For the last 96 of 136 seconds the microphone was dead, and most of the other side
  too. The level stopped moving and the live transcript stopped. Margin said nothing,
  during the call or in the finished meeting.
- Why it was quiet: D68 reads the microphone once, at 30 s. The stall rule of D99 sees no
  stall, because core now fills a dead side with silence, so the files grow. The line of
  D104 for a silent call side waits two minutes.
- **Changed by D138:** for your side too, the proof is core's log, and not the zeros.
- The proof for your side is exact zeros. A working microphone in a quiet room is never
  exact zeros. Options: a low level (it cannot tell a quiet person from a dead device), or
  exact zeros. Pick: **exact zeros**, for 5 s, in the voice stem (in person, in the
  recording), for the whole recording. Before the first sound of the microphone it is
  10 s, as a Bluetooth microphone that connects sends zeros for some seconds. The check
  reads the last second of the file, which the level check reads already. A gap of more
  than 5 s (sleep) starts the count again. D68 stays for a very low microphone.
- The other side is exact zeros when nobody speaks, on Windows and on macOS. So zeros are
  no proof there. The proof is core's log: on Windows it says that the call output was
  interrupted, lost or has no device, and that capture follows a device again. Margin reads
  those lines. It needs no change of core. On macOS core v0.34.2 writes no such line. The pin
  since 2026-12-25 does (D104), so Margin says it on both systems (UPSTREAM-PATCHES.md #29).
- That core also writes
  `recording_part_lost` with the side, the start and the end of each part. Margin reads the
  lines of the call side when they are there, during the recording and once more after
  Stop. A part of less than 5 s is a switch of the output and is left out. In the finished
  meeting it still counts only where the system stem is exact zeros, but for a `stand_in`. An
  end that is within 2 s of an end of the zeros is that end. For your side, exact zeros stay
  the proof.
- Words. The sentence names the side and the time, asks to check the device, and says that
  Margin keeps trying. It is true for a mute button too. When your side is zeros and the
  call is silent at the same time, one sentence says both. When a side is back, the live
  view says from which time, for a minute. It shows in the window and in the recording
  chip, if the system has one. The chip has no room for the sentence: it says "Audio
  problem" and has the sentence in its tooltip.
- Notifications: one for each loss, and not more than one a minute. A loss that starts in
  that minute gets its notification after it, if it still holds.
- The level: the rule in the middle is the level of the mixed recording, so it moves while
  one side is dead. A call now also has a small meter for each side in the line under the
  title. A meter and the rule show nothing when no audio file grows for 3 s, as core keeps
  its last level then.
- The finished meeting. Options: write the missing parts into the meeting file, keep them
  from the live check, or read them from the audio. Pick: **read them from the audio**
  (`missingaudio.rs`). The file format does not change, the times are exact, and a meeting
  that was recorded before this version gets them too. Your side: runs of exact zeros of
  5 s or more. The other side: only inside a time that the live check saw as lost. The
  result is kept in `state/missing-audio/`, so it stays when old audio is deleted. The
  meeting page has one line at the top and one in the transcript at that place.
- Not picked: core's `recording_health` for this. It has ratios and kinds, and no times.
  Its notice stays (D99). The notice for gaps with no side is left out when the parts say
  more. The notice for a side that the parts name keeps only what the transcript holds, because
  "was not recorded" is not true for a side that is missing for a part of the time.
- Cost: a microphone with a noise gate can give exact zeros while you are silent. It then
  gets a warning that is not needed. A meeting that was not opened before its audio was
  deleted has no parts.
- Only a recording that Margin made gets the line (new fact: D108 adds files of other
  programs, and digital silence in them is no fault of a microphone). The moment of Stop in
  the job record is the proof. Cost: a meeting with no job record, such as one from before a
  Reset, gets no new line.
- The start and the end in `recording_part_lost` are clock times, and the audio does not have
  the time that the computer slept. Margin keeps a list of where the clock is in the audio,
  and changes each into a time of the recording. This also holds for a sleep before the loss.
  Core writes a loss that goes on over a sleep as two parts, and Margin says it as one.
- `stand_in` in that line means that core recorded another output in place of the one that it
  lost. Then there is sound, and the call can still be missing. Margin says "may be missing"
  and does not ask for zeros in the stem. Core writes it on Windows only.
- Tested with the lines that the pinned core writes. `corelines_tests.rs` plays eight
  recordings that core made with its fake devices: a lost microphone, call side and both, on
  a call and in person, with a return and without.
- Not tested on a real device or a real call.

## Home, search and the Trash (0.0.13)

### D120. Dates in the search box, and search in the chosen folder
- New fact: the owner remembers when a meeting was, more often than its words. "pricing last
  week" found nothing.
- **Where the words are read.** Options: in the window, or in the backend. Pick: the backend
  (`datewords.rs`), because it has the dates of the meetings and it is one place to test.
- **Words.** "today", "yesterday", a weekday, "last" and a weekday, "this week", "last week",
  "this month", "last month", "dec 15", "15 dec", a month name, a month with a year, "15/12"
  and "2025-12-15". Numbers are day first.
- A date is today or in the past, so "dec 30" before 30 December is in the year before.
- A weekday is the newest one, today included. "last monday" is before today.
- A short month name alone ("dec", "mar") is not a date. It is too often something else.
- **What a date does.** The meetings of those days match the other words. A line above the
  results says which days, as the typo correction does (D93).
- **Nothing gets lost.** A meeting with the date words in its title is found too. "may" and
  "march" alone are also words, so a meeting that has the word is found too. When no meeting
  of those days matches, Margin searches the words as typed and says that the days had none.
- The other option was to search the words first and read a date only when they find
  nothing. Transcripts say "yesterday" and "last week" often, so the date would almost never
  work.
- The MCP server (D113) reads no dates. Claude can give it words only, as before.
- **Folder.** A search looks in the folder that the list shows, and one click searches
  everywhere. Before, it always looked everywhere. Hidden is searched only when Hidden is
  chosen.

### D121. A search result opens at its line
- New fact: a result showed the line, and a click opened the top of the meeting.
- The search gives the section and the line with each hit, and in the transcript the number
  of the line. The window scrolls there and marks it for about 2 seconds.
- In your notes, the notepad is one text box. Options: (a) select the line, (b) a band
  behind it. Pick: (b). A selection moves the caret, and the next key would replace the line.
- A hit in the title or the people only has no line. The meeting opens at the top, as before.
- Not done: the line stays where it was when the summary or the notes change in the meantime.

### D122. A meeting in the Trash leaves no name in Margin's folder
- New fact: a review found that core never deletes its job records, and a record keeps the
  title and the people of the calendar event.
- **Records.** Options: (a) delete the record, (b) take the parts that name the meeting out of
  it. Pick: (b). The record still says when the job ran, so a meeting that you put back has
  its times and its facts again. The parts are the title, the calendar event, the notes, the
  other text that went to core, the error and the two paths.
- In place of the path of the meeting file, the record has a mark that is made from the path
  and does not show it. A file that comes back at the same place finds its record. A file
  that comes back at another place opens with no times.
- A record of a failed job stays as it is. *Try again* needs it. So does its draft.
- A meeting that another program renamed is matched to its record by the second at which
  its recording started.
- **The rest.** Drafts, rolling pieces and the live transcript of that recording go. Ask
  removes each answer that used the meeting or named it, and each question that named it,
  and starts a new Claude session for that conversation. The other option was to delete whole
  conversations.
- The logs and core's event log get `-` in place of the names. The length of the file stays,
  so a log that Margin writes at that moment is not harmed.
- Core keeps speaker corrections in `overlays.db`, with the path and the names. It has no
  function to remove them. Margin removes the rows with `rusqlite`, which core already
  brings. `Cargo.lock` gets no new package.
- Notes that wait in a draft go into the file first, so they are in the Trash with it.
- **Added recordings (D108).** The entry in the list of added files stays, with the hash of the
  content, so the phone folder does not add the file again. Its title goes. The name of the file
  becomes a mark, as the path does. The copy of the list and a list that was damaged lose the
  name too. The same file added by hand is wanted again, as before.
- **A Note and its meeting** know each other by the ids of their jobs. Those stay, so the link is
  there again when the file comes back to the same place.
- **The calendar (D118).** The open question about the meeting and the event in its draft go. The
  list of offers has only hashes. The events that Margin keeps for the calendar stay until the day
  after, because the calendar would bring them back in 5 minutes.
- **What stays.** The record of a failed job. The audio of a recording with no speech, which
  core keeps with the job. Voice samples, which are saved under a person's name and not under
  a meeting. Claude's own history of an Ask session, outside Margin. Meetings that an older
  Margin put in the Trash, and files that you delete outside Margin.

### D123. The start page shows today
- New fact: the owner reads the same explanation each day.
- With no meeting yet, the page is as it was. After that it has the day, the two ways to
  record, the next events of your calendar, and the meetings of today. A day with none shows
  one line and the last 4 meetings. A hidden meeting never shows here.
  **Changed by D140 on 26 December 2026:** this is the page of *All meetings*. Each folder, *Not
  sorted* and *Hidden* have a page of their own, and a folder can stay off this one.
- **Events.** They come from the calendars of D118, on both systems. Margin reads what it has
  already, and asks no provider for this. An event that is in two calendars shows once. The page
  shows the events that look like a meeting, with the rule of the offers, and no time that shows
  as free. When a calendar gave no whole answer, the page shows no events: the next one could be
  missing.
- *Record call* is beside the next event, and beside each one that starts at the same time. The
  click names the event, so it is the click that D118 asks for: title, people, folder and the call
  link. That holds from 10 minutes before the start until the end of the event, as for a yes to
  the question.
- **A click before that time.** Options: (a) take the event anyway, (b) refuse, (c) record with
  the title only. Pick: (c). An hour before the meeting, the talk can be a private one, and the
  folder decides which Claude account reads it. When the recording runs until the time of the
  event, Margin asks "Is this…?" after *Stop*. When it ended before, it asks nothing.

## Small polish (0.0.13)

### D124. A long title ends at a whole word
- New fact: core cuts a title after 57 characters and adds "...", often in the middle of a
  word (issue #37). It does this to the first words of a transcript and to a long calendar
  title.
- **Which titles.** Exactly 60 characters that end in "...", which is the shape of core's cut.
  Another title stays as it is, also when it ends in dots. A test reads core's source, so a
  change of the cut fails the build.
- **The cut.** After the last whole word, then one "…". No comma, dash, "and", "the" or their
  like, in English or Hindi, stays before it. Core does not say where its cut fell, so the
  last word goes even when it was whole.
- **Files.** Options: (a) change the title in every old file, (b) show it cut at a word and
  leave the file, (c) both for new meetings. Pick: (c). The list shows an old meeting with
  whole words and its file stays. A new meeting gets the title in its file when it is ready.
  No file gets a new name.
- The menu bar cuts its recent meetings at a word too. A row of the list and of the start
  page can take two lines, because a single line was cut inside a word by the style.
- Not done: the rest of #37, where a summary names a meeting that has a fallback title.
  Margin does that for a meeting with no title at Stop (D59).

### D125. Copy gives formatted text and Markdown
- New fact: Markdown pasted into mail and documents shows its marks.
- Options: a second button or a second menu, or both forms in one copy. Pick: **both forms**.
  The clipboard gets HTML and the Markdown as plain text, and each program takes what it
  can use. The menu of *Copy* stays as it was.
- A checkbox is the character ☐ or ☑, because mail and document programs drop a checkbox
  input. A link stays only when it goes to the web or to a mail address.
- Margin makes the HTML from the Markdown that it writes, with no new library.

### D126. The text size is a zoom of the main window
- New fact: the smallest text was hard to read, and there was no way to make it larger.
- Options: (a) scale the font sizes in the styles, (b) zoom the window, as a browser does.
  Pick: **(b)**. The whole page wraps as in a narrow window, so nothing is cut.
- 90, 100, 110, 125 and 150 percent. Settings → General, and ⌘ or Ctrl with plus, minus and 0.
  Margin keeps the size in its own prefs.
- The recording chip is another window and keeps its size. The notepad view counts the size,
  so a zoomed window that is narrow for the page counts as narrow.
- The smallest text is now 12 px. It was 10.5 to 11.5 px in 23 places.

### D127. The player has speed, skip and keys
- Speed 1×, 1.25×, 1.5× and 2× on one button that steps through them. Margin remembers it.
  Back and forward 10 seconds.
- **Keys.** Space plays and pauses, and Left and Right go 10 seconds, when no text field, menu
  or dialog has the focus. A button or link that the keyboard is on keeps Space, because Space
  presses it. A button that you clicked does not, so Space plays after a click on a time.

### D128. A word of the transcript can go to "Names and words"
- New fact: the fix for a wrong word was in Settings, far from where you see it.
- A selection of one to five words in a line shows *Add to names and words*. *More* has the
  same item for the keyboard. The box shows the whole list of Settings with the word in it
  and selected, so you type the right spelling. It says that the next meetings get it and
  this one does not change.
- Core gives the transcriber at most 8 hints: first the people of the meeting, then words of
  the list in alphabetical order. So a word at the end of a long list can miss. The box says
  to keep the list short.
- Not done: core can also replace a known misspelling in each new transcript. Margin does not
  record the wrong spelling for that yet.

### D129. At most two lines above a meeting
- New fact: the question of the calendar (D118), a missing side (D117), "Made from your note"
  (D108), "No speech was detected" and a job that still runs each put a line above the meeting.
  Together they push the summary off the page.
- Options: (a) all of them, (b) one box with a list, (c) two, in a fixed order, and one click for
  the rest. Pick: **(c)**. The order is what the user must do: a job that runs, no speech, the
  question, what is missing, where it came from.
- What is missing and what the transcript holds are one subject, so they are one text.
- In a recording the order is: a side that is not recorded now, the question, a side that works
  again, how far the transcription is. There is no click for the rest, because each line goes
  away or comes back by itself.
- A summary that failed is a message and not a line. *Summarize* is then the main button.
## Windows gets what the Mac has (0.0.13)

### D119. Open at login, the call suggestion and the recording chip are on Windows too
The call suggestion and the silent call recording below now apply to macOS too. The new facts
are under *Both systems*.
- New fact against D62: the owner's rule is that each feature exists on both systems.
- **Open at login, two builds.** The installer and the Store package need different ways to
  start at sign-in.
  - The installer: options were a shortcut in the Startup folder, a scheduled task, or a
    value of the `Run` key of the user. Pick: **the `Run` key**. It needs no administrator,
    Task Manager lists it, and the uninstaller of the installer already deletes a value
    with the name of the product. The path is in quotes.
  - The Store package: a `Run` value in a package stays in the package. Pick: **the startup
    task** of the manifest (`windows.startupTask`, with the parameter `--at-login`) and the
    `StartupTask` API. It is off until the person turns it on. The identity of the package
    does not change.
- **The person's own switch wins.** Windows lets the person turn a startup entry off in Task
  Manager and in Settings. A program cannot turn it on again. Margin shows the switch off
  there and says where to turn it on. For a `Run` value, Windows keeps that answer under
  `StartupApproved`, which Microsoft does not document. The package API says it in its
  state.
- The main window of the Windows build is now made hidden, and Margin shows it unless
  Windows started it at sign-in. Before, it would show for a moment at each sign-in.
- Checked on 2026-12-25. With a test package of another identity, made from the manifest,
  the switch was off, then on, then off. With the state that Task Manager writes, Margin
  showed it off and could not turn it on. A start with `--at-login` showed no window. Not
  tried: a real sign-in, for both builds.
- **Call suggestion: the open microphone, not the open program.** New fact against D104: the
  audio sessions of the capture devices give the process and the state of each open stream,
  to a program with no administrator rights. A call program with an active session is in a
  call.
  - Who counts: call programs by file name, and browsers. New Teams records in a WebView2
    process, so Margin takes its parent. Margin, dictation, Voice Access and recorder
    programs are not in the list, so they never count. A file name in
    `call_detection.apps` of core's config counts too.
  - A browser holds the microphone also for pages that are no call. So the words are *Your
    browser is using the microphone*, and they do not claim a call.
  - Looks or notifications: Windows can tell a program of a new session. Those messages come
    on threads that Windows owns, and COM work there caused a serious fault in core before.
    Pick: **one look every 5 s** on one thread of Margin, with its own apartment. No callback
    is registered.
  - Margin asks on the second look, so a test sound does not ask. One question for each
    call. None while Margin records, and none after Stop for that call. How long a call lasts
    with no stream is under *Both systems*.
  - A muted microphone counts. The session stays active, and only its level is zero. Measured on
    2026-12-25 with a microphone that gave level 0 and with one that Windows muted. A call program
    whose microphone goes away has no session until it opens another one, so the question waits.
- CPU, measured on 2026-12-25 with a debug build: one look takes less than 1 ms of one core,
  and about 12 ms when a new program has the microphone, because Margin then reads the list
  of processes. It keeps the names, so it reads the list one time. The audio service of
  Windows does about 0.4 ms of work more for each look. One look every 5 s is about 0.02 %
  of one core.
- Tried on 2026-12-25 with a test program that opens the microphone and takes no sound. The
  banner came after about 9 s, and Windows kept the notification. In the test of the app,
  the notification went to the notification centre with no banner on screen.
- **Both systems (2026-12-25).** The owner's rule is that a fault goes to both systems, not
  only a feature. Two facts about macOS:
  - The sentence of *Stop after silence*, "A call that is still going keeps recording", was
    false there. Core's `RecordingSafetyGuard` keeps a silent recording only when its intent
    is Call and a call app runs. `record_to_wav_dual_source` sets that intent only with
    `recording.auto_call_intent`, which is off by default, and Margin never sets it. So a
    call with 30 quiet minutes ended after a one-minute warning.
  - The suggestion used a list of open programs. Zoom and Teams stay open all day on a Mac
    too, and a call in a browser was never found.
- **macOS reads the process objects of Core Audio.** `kAudioHardwarePropertyProcessObjectList`
  gives one object for each program that talks to Core Audio, with its process id, its bundle
  id and `kAudioProcessPropertyIsRunningInput` (macOS 14.2 and later). The rules of Windows
  are now in `calldetect.rs` for both systems. `micwatch.rs` and `micwatch_mac.rs` only read.
  - Permission: Apple's documentation names none for these properties. It names a prompt for
    a microphone and for a tap. On 2026-12-25 one read by a developer build saw 32 processes.
    The privacy log of macOS showed only silent checks (`preflight=true`) by `coreaudiod`,
    and no prompt.
  - Names are bundle ids, and an id also covers the ids below it, such as
    `com.google.Chrome.helper`. A helper with an id of its own belongs to the process that
    macOS holds responsible for it: Safari records in `com.apple.WebKit.GPU`. The function
    for that (`responsibility_get_pid_responsible_for_pid`) is not public, so Margin looks it
    up at run time. Without it, a WebKit process counts as a browser.
  - Margin's own capture is an open microphone, so Margin leaves out its own process and its
    bundle id. Dictation, Siri, Voice Memos and other recorders are not in the list. A name
    in core's `call_detection.apps` counts: a bundle id, an app name or a file name.
  - The list of open programs is gone. A call program that Margin does not know, and that the
    config does not list, gets no question. Before, the three default names of core got one.
- **A program that closes the microphone on mute.** What is known: a study of 2022 (Yang and
  others, *Are You Really Muted?*, PoPETs 2022) found that each native meeting app it tested
  could read the microphone while muted. Nobody checked today's versions of the programs in
  the list. A browser page can close the microphone or keep it open.
  - Options: 30 s, as before. 2 minutes. 10 minutes or more. Also count a program that plays
    sound as in a call.
  - Pick: **2 minutes**, and while a call records, **sound on the call side** also says that
    the call goes on. A person who only listens is then not cut, however long the mute.
  - 30 s asked again after a short mute. A much longer time would miss the next call of a day
    with calls back to back. A program that plays sound is not used: it can keep an output
    open with no call, and then a call never ends.
  - Cost: with no recording, a program that closes the microphone for more than 2 minutes
    asks again. A new call in the same program within 2 minutes gets no question.
- **A silent call recording.** Options for macOS: set `auto_call_intent` (core then keeps
  each recording while Zoom is open, which is all day, and it never finds a browser), change
  core, or send the same extend signal as on Windows. Pick: **the signal**. `Stop after
  silence` keeps one sentence for both systems, and it is now true on both.
  - A browser tab or a call window can hold the microphone after the call. **Margin stops
    the signal after 1 hour with no sound on either side.** Core's limit then counts again,
    so such a recording ends about an hour and the chosen limit after the last sound. Core's
    longest recording of 8 hours stays. A room with noise is sound, for core and for Margin,
    so there only the 8 hours end it, as before.
- **CPU on macOS**, measured on 2026-12-25 on a MacBook Air M4 with 32 processes, debug
  build, looks back to back: one look takes 0.2 to 0.5 ms of one core in Margin and 1.5 to
  3 ms in `coreaudiod`. One look every 5 s is less than 0.1 % of one core. The old check ran
  `ps`, about 26 ms, every 15 s.
- Checked on macOS: unit tests with a fake list of programs, and the end-to-end pass with a
  file in place of the system (`MARGIN_SIMULATE_CALLS`), so that it needs no microphone.
  Not tried: a real call, and a real program with an open microphone.
- **The recording chip.** New fact against D62: a window that is topmost, a tool window and
  never active shows above a full-screen window on Windows 11, and takes no key from it. So
  the reason of D62 does not stop a chip.
  - It is the chip of D53, with the same page, words and default (on). As on macOS, a Start
    hides the main window, and the chip shows while the window is not visible. Options were
    to keep the window as before, or to do as macOS does. Pick: **as macOS does**, because
    the chip is now there to bring the window back.
  - The window has no frame, is always on top, is not in the taskbar or Alt+Tab, and is
    never active (`WS_EX_NOACTIVATE`). A click on it leaves the keys with the call.
  - It sits at the right edge of the work area of the monitor of the main window. The place
    is a fraction of the height, as on macOS.
  - *Hide Margin from screen sharing* hides it too.
  - The rules for when it shows and where it sits moved from `chip.rs` to `chip_rules.rs`,
    which both systems use.
  - Cost: a window that is never active takes no keyboard. Tab, the arrow keys and Escape
    do not reach the chip. Ctrl+Alt+Shift+R still stops the recording.
  - Checked on 2026-12-25 (a debug build in a sandbox, one monitor at 100 %, a full-screen
    test window in place of a call): Record call hides the window and shows the chip. The
    test window keeps the keyboard, also after a click on the chip. Stop asks two times. A
    drag moves the chip and keeps the place. *Open notes* and Minimize hide and show it. A
    screen capture does not see it when *Hide Margin from screen sharing* is on.
  - Not tried: a second monitor, another scale, virtual desktops, a real call program,
    Narrator, and a program that takes the screen in exclusive mode.

### D130. One question for a call that is in the calendar, and what counts as sound
New fact: the calendar offer (D118), the call suggestion (D119) and the warning for a lost side
(D117) are now in one version, on both systems.
- **The calendar offer wins.** A meeting in Zoom gave two messages in the same minute. The offer
  has the title, the people and the folder. The suggestion has none of them.
  - Margin says nothing about a call when a meeting was offered and started less than 10 minutes
    ago, or when the calendar has one that it offers now. This is also so after the person closed
    the offer: it is the same meeting.
  - An offer that comes after the suggestion takes its place in the window. A notification that
    is on the screen stays, because Margin does not take notifications back.
  - After the 10 minutes, a call is a new question. Cost: a different call in that time gets no
    suggestion.
- **A click on the suggestion is a start by hand.** The recording has no title and no folder,
  and the question "Is this ...?" can follow (D118).
- **The suggestion ends** when a recording starts in any way, and when the call is over. Before,
  it stayed in the window until a click.
- **A lost side is not sound.** Its file stops, and its last second stays. When that second was
  loud, the hour of D119 never started, and a browser tab with the microphone kept the recording
  for 8 hours. Now only a file that grew counts.
- **When a recording ends by itself**, with a call program that still has the microphone: after
  an hour with no sound on either side, and then the limit of *Stop after silence*. A lost call
  side does not change this. Options were to wait longer while a side is lost, or to keep the
  hour. Pick: **the hour**. The warning shows from the start, one word into the microphone starts
  the hour again, and a recording with no sound on both sides has nothing to lose.
- **The microphone of Margin** is never a call. The list has only call programs and browsers, and
  a microphone that core opens in place of a lost one is in the same process.
- **On Windows the window hides at Start**, as on macOS. Each warning about a side has a
  notification, and the chip shows *Audio problem*. The calendar question waits: it is in the
  window during the recording, and on the finished meeting.

### D131. The records of the finished jobs stay in memory
New fact: core keeps one record for each job for ever, and with 5,000 of them Margin was slow.
Many questions ask which job wrote a meeting file. Each answer asked the disk for the real path
of every record. Opening one meeting did that about eight times. Each move of a meeting changed
one record, and after it Margin read all the records again, two times for each meeting.
- Options: delete old records, keep a list of our own on the disk, or keep the records in memory.
  Pick: **in memory** (`records.rs`). Old records have the times of each meeting (D58), and a
  second list on the disk can say something else than the records.
- A record is found by the file name of its meeting, and only then by the real path. When the
  folder of the records changes, Margin reads the records that changed, and no other.
- A move of many meetings, *Sort them now* and *Move to Trash* look at the records once.
- After one second, a move says how far it is. *Move to Trash* says that it works.
- Measured on 2026-12-25 (M4, debug build, a sandbox with 1,000 meetings and 5,000 records):

| | Before | After |
|---|---|---|
| Open a meeting, first time | 0.43 s | 0.02 s |
| Open a meeting, second time | 0.23 s | 0.01 s |
| Move 100 meetings | 58.4 s | 2.1 s |
| Move one meeting to the Trash | 0.73 s | 0.12 s |

- Cost: about 1 kB of memory for each record.

### D132. Each job that ended is finished, also with many jobs or a closed Margin
New fact: Margin finished only the 30 jobs that the window shows. With more jobs, a meeting kept
no notes, no title, no folder and no summary. A meeting that became ready while Margin was
closed got its notes at the next start, and no summary and no message.
- **The watcher has a list of its own**: the jobs that ended since its last look, and each ended
  job that still has a file in the drafts folder. The window still shows 30.
- **A mark says that a job is not over for Margin.** Each job in the queue has
  `drafts/<job>.new`. Margin removes it when the meeting has its notes and its folder and the
  summary has started. So a job with a mark at the start ended while Margin was closed. It gets
  its summary and its message then.
- **An update sends no old meeting to Claude.** An older version made no marks. For its jobs,
  Margin writes a summary only when the job ended in the last day, left something in the drafts
  folder, and the meeting has no summary. Every older job gets its notes and its folder only.
- Options for a job with no mark were the time of the last Quit, or every job that left
  something. Pick: **the last day**. The time of a Quit is not there after a crash.
- Cost: when Margin ends while it writes a summary, that summary does not start again by itself.
  *Summarize* in the meeting still writes it.

### D133. The first folder and the first Hide do not wait
New fact: the first Hide was refused while a job or a summary ran. That is the moment in which a
person wants to hide a private call. The refusal protected the wall (D107): a summary from before
the wall could send its next part, and the worker could ask Claude for the names of the speakers.
- **Each summary has a process of its own**, also before the first folder and with Ollama. So
  Margin can stop it. The first folder and the first Hide stop every summary that runs. A meeting
  that Claude may still read gets its summary again, and a hidden one does not.
- **The worker goes on**, because a stop loses the transcript. Before the wall it starts Claude
  only through Margin's own small program. That one looks for the wall before each start, and
  every 50 ms while Claude runs. When the wall is on, it ends Claude and sends nothing.
- Options for the worker were to stop it, or to take the names of speakers from Claude away for
  everyone. Pick: **the small program**. The first loses up to an hour of work, and the second
  takes a function away.
- **Margin still refuses** in two rare cases, because it cannot hold back what runs: a worker of
  an older version that still runs after an update, and a config that the user edited, with
  another agent program, a `post_record` command or core's knowledge base.
- Cost: what Claude read before the click stays read. A summary with Ollama that runs at the
  moment of the first folder starts again from its beginning.

### D134. The start page says what needs the person
New fact: after a full disk, the message named a place where the audio was not, and nothing in
Margin showed that the audio existed. With the meetings folder gone (a disk that is not
connected), Margin made a new, empty folder and looked as if all meetings were lost. After a
change of the folder, each folder silently lost its Claude account.
- **The top of the start page** has a message for each of these, until the person did something
  (`homenotes.rs`). A notification goes away, and a log has no reader.
- **Audio with no meeting** has *Make a meeting* and its real place. When Margin cannot move old
  audio out of the place where core records, Start is refused. The recorder would write over it.
- **A meetings folder that is gone** stays gone. *Choose the folder…* is the way out. Only a
  recording makes the folder again, because a meeting must not be lost, and then the page says
  where it went. Options for the recording were to refuse it, or to use another place. Pick:
  **the same path**, the one that the person knows.
- **The account of a folder** still counts for one place only (D107). The page asks for it again,
  with a button for each folder. Margin does not take it over, because the folder in the new
  place can hold the meetings of another person.
- **A failed job says what to click in Margin**, not a command of the minutes CLI.
- **Reset with *Keep my meetings*** also keeps what the person typed for a recording that is no
  meeting: title, notes and live lines, as a Markdown file beside the audio in
  `failed-captures`. When it cannot write them, Reset stops before it deletes anything.

### D135. The Windows uninstaller deletes the calendar links
New fact: calendar links (D118) are in the Credential Manager, so they stayed after an uninstall.
Whoever has such a link can read the calendar.
- Options: only say so, let the script of the uninstaller find the entries, or let `margin.exe`
  delete them. Pick: **`margin.exe --forget-calendar-links`**, which the uninstaller runs before
  it deletes the exe. It is the code of Reset, so the names of the entries are in one place.
- An update keeps the links. A new setup exe that the user starts by hand can remove the old
  version first, and that keeps them too.
- The settings of Margin stay after an uninstall. After a new install, a calendar without its link
  asks for it again.
- The Store package runs no code of Margin at an uninstall, and neither does a Mac. PRIVACY.md
  says what to do there.

### D136. A helper on Windows is in its job from its first moment
New fact: a helper for Claude started asleep, and Margin then put it in its Job Object and woke it.
A Margin that was killed in between left a process that never woke up. It locks `margin.exe` until
the next start of Windows, so an update fails. 7 of 50 kills around a question left one.
- Options: a shorter moment, a cleanup at the next start, or `CreateProcessW` with the job in the
  attributes (`PROC_THREAD_ATTRIBUTE_JOB_LIST`). Pick: **the attributes**. There is no such moment
  then. When Windows refuses, nothing starts and the message says so, because the wall between two
  accounts (D107) needs a run that Margin can stop.
- The standard library cannot do this in stable Rust, and it has the safe rules for the arguments of
  a `claude.cmd`. So only `margin.exe` starts this way. For a question, `margin.exe --claude-hold`
  starts `claude` with the standard library, and `claude` is in the same job.
- The processing worker lives on after Margin by design. Windows makes each process asleep, also in
  a plain start. So the worker is born in such a job too, and the job lets it go when it runs. What
  core starts for the worker ends with the worker.
- Not in a job: `claude --help`, `claude auth status` and `claude mcp add`. They are short and get no
  text of a meeting, and `mcp add` must finish its write.
- `src-tauri/tests/killed.rs` kills Margin at random moments. After the change, 300 kills left
  nothing, and each worker that had started finished its job.

### D137. A speech model for Hindi and English, and setup says which model to take
New fact: a real call of 6.5 minutes, with Hindi and English in turn, went through Balanced on
Windows. The recording was complete, but most of the English of one person came out as Hindi
letters with no meaning. The same recording went through the other models:

| Model, language | English | Hindi |
|---|---|---|
| Balanced, Auto-detect | hard to read | hard to read |
| Best, Auto-detect | right | mostly as English, the amounts of money lost |
| Best, Hindi | partly with no meaning | right |
| TheWhisper, Auto-detect | right, some of it in Hindi letters | right, with the amounts |

This is one call, compared by reading. On test audio with a known text, TheWhisper had 9 to 18 % of
the words wrong, and Best 27 to 47 %.
- Options: Best with Hindi as the language, a model for each stretch of speech, or TheWhisper as one
  more choice. Pick: **one more choice**, with the name *Hindi and English*. It is not the default:
  it writes many English words in Hindi letters, and a search for "slide" does not find स्लाइड.
- Balanced is now "Recommended for English" and names the new model, because setup shows only the
  text of the model that is selected. Before, it said "Recommended" to everyone.
- The model is TheWhisper large-v3-turbo by TheStage AI, CC BY 4.0. The ggml file is the upload of
  a person, one week old. So Margin hosts its own copy on its releases page, with the credit, and
  the app refuses a download that does not have the known SHA-256.
- The tag of that release is `0.0.0-model-hindi-1`, and it is a prerelease. So the updater does not
  see it, the release workflow does not start, and the Homebrew workflow skips it.
- The live transcript uses Balanced with this model too. Its Hindi stays rough until the recording
  ends.

### D138. Silence is no proof that a microphone stopped
New fact: on the first day of 0.0.13, a real call of two hours said "Your side is missing in 216
places, 1:21:49 in all". A device does not fail 216 times, with speech in between. A microphone with
a noise gate or voice isolation gives exact zeros while its user does not speak. D117 had this as a
cost that nobody had measured.
- Options: a longer time of zeros, a check whether the file has many short runs of zeros, or the
  proof that the call side has already, core's log. Pick: **core's log**, on macOS and on Windows. Core
  writes `microphone_lost`, `microphone_opened` and `recording_part_lost` with the side `microphone`.
  A user who listens for ten minutes has the same zeros as a dead device, so no time is long enough.
- The zeros still give the exact ends. The live warning needs 5 s of zeros after the line of core. Core
  writes the line a moment late, so zeros up to 2 s before it belong to the loss. On macOS the file is
  up to 1.8 s behind the line, so only sound more than 3 s after it says that the device works.
- Cost: a microphone that sends zeros and no error in the middle of a call gets no warning. The check
  of its level 30 s after Start (D68) stays. A meeting from before this version has no line about your
  side, as nothing kept core's lines for it.
- Parts that 0.0.13 kept for your side, or for a recording in person, are not shown. `RULE` in
  `missingaudio.rs` says by which rule the parts were found.
- **Opening a meeting reads no audio.** `read_meeting` read both stems when nothing was kept. That
  takes 1 to 2 s for two hours of audio on a disk. On that Mac, which keeps files in iCloud, the reads
  waited for 15 s or more, and the page stayed empty. With no loss in the log there is nothing to look for. With
  one, the parts are found when the meeting gets ready, and a file that is only in the cloud is not read.
- One exception: a meeting where 0.0.13 kept a loss of the call side has its audio read once, when
  the audio is on this computer.
- **The other texts.** The notice of a call with one silent side said "Your microphone was not
  recorded". Core only knows that it had no sound, and a person who listens is silent too. It says now
  "No sound came from your microphone." The check 30 s after Start says "If you have spoken, check".
- **The start page** said "Your first meeting starts here." until the list was read. With files in the
  cloud that takes long, and it looks as if the meetings are gone. It says "Reading your meetings…".
- **The player.** WebKit gives up on a file that sends nothing for 10 s. `meeting_audio` now reads the
  start of the recording before the player gets its address, so the download can take its time.

### D139. After an update, the new Margin starts when the old one has ended
- New fact: on macOS, "Restart to update" left the icon that the user keeps in the Dock without its
  app, and put a second icon beside it. `app.restart()` opens the new app while the old one runs. The
  Dock then sees that its icon belongs to a running app, and makes a new one.
- Options: (a) keep the folder of the app and exchange only its contents, (b) a helper that waits for
  the end of the old process and then opens the app. Pick: **(b)**. With (a) the old process still
  runs, so the second icon stays.
- The helper is `/bin/sh` with a fixed text, in its own process group. It opens the app after about a
  minute in any case. The argument of the login item does not go to the new process, so its window opens. A
  recording that starts while the question or the install runs is saved first.
- Windows starts as before. There the setup starts the new version after Margin ended.
- Cost: the update that brings this change is still installed by the old version. After that one, the
  second icon can come once more. *Quit* installs the update too, and has no such fault.
- Not seen on a real Dock: the cause comes from the code of Tauri and of the Dock.

### D140. Each folder has a home page, and a folder can stay off the main one
- New fact: the owner wants a way back to the start page, and does not want to see the meetings of
  each folder there. A click on a folder changed only the list, and the open meeting stayed.
- **The way home.** The logo in the sidebar is a button, and ⌘⇧H (Ctrl+Shift+H on Windows) does the
  same with the sidebar closed and from Settings. No menu and no other shortcut of Margin uses
  these keys. The logo is in the strip that moves the window, but Tauri does not drag from a button.
- **A click on a folder.** Options: (a) change only the list, as before, (b) open the page of the
  folder when no meeting is open, (c) open it always. Pick: **(c)**. One click then always does the
  same. It leaves the open meeting or the live notes, as a click on a meeting does, and the typed
  notes are saved. A drop on a folder and its ⋯ button do not open it.
  - In a narrow window the click closes the drawer, so the page shows. With a text in the search
    box the drawer stays open, because the results are in it.
- **The page of a folder** has the name as its heading and the same parts as D123, for this folder
  only. A folder with no meeting has one line. The first page, "Your first meeting starts here.", is
  only for *All meetings* of a Margin with no meeting.
  - The record buttons do the same as before. A new recording does not go into the folder of the
    page, because the folder decides which Claude account reads it (D107, D118).
  - During a recording the record buttons are off on each home page. A second one cannot start.
- **What needs the person (D134).** All of it shows on the page of *All meetings*, which opens at
  the start. Options for a folder: all of it, none, or the part that is about this page. Pick: **that
  part**. A meetings folder that is gone shows on each page, or the page would look as if the
  meetings are lost. An account to choose again shows on the page of its folder. Audio with no
  meeting and old notes are in no folder.
- **"Show on the home page"** is a switch in the settings of a folder, on by default. Options: a
  switch for each meeting, or for each folder. Pick: **each folder**. *Hidden* is there for one
  meeting.
  - Off leaves the folder out of the page of *All meetings* only: its meetings, its recordings that
    are still processed, and its calendar events, because the names are what the user does not
    want to see there. The list, the search, the page of the folder and its Claude account
    stay the same.
  - It is `on_home` in `folders.json`. A file without it counts as on. The wall never reads it.
  - A hidden meeting shows on the page of *Hidden* only.
- **Calendar events** come with the folder that a click on them would give (`merge::folder_of`). An
  event with no folder shows on *All meetings* and on *Not sorted*.
- **A recording that is still processed** shows on the page of the folder that it goes to: the one
  that the user chose, or the one of the event that the user clicked (`placement::known`). When
  Margin does not know it yet, it shows on *All meetings* and *Not sorted*.
- Cost: the banner for a call and the notification still name an event of a folder that is off.
  They offer to record it. The sidebar lists each recording that is still processed.
- Cost: an older version drops the switch when it saves `folders.json`. The folder is then on.

### D141. Stop after silence counts also while a device is away
- New fact: a recording where a device was away ran on for up to 8 hours. The user ended the call and
  switched the headset off. *Stop after silence* did not count then, so the recording went on with
  all that the computer played.
- This changes the rule of D104 from 2026-12-25. That rule kept the recording, because the silence
  of a lost device does not say that the user forgot it. But the user can also have left, and then
  nothing else stops it.
- Options: (a) keep the old rule, (b) a second and longer limit while a device is away, (c) count
  always. Pick: **(c)**. One rule is easy to say, and it is what Settings promises. The warning for a
  lost side (D117) shows from the start, and core warns one minute before the stop (D142).
- These do not end a recording:
  - Any sound of the side that works. On Windows, while no microphone works, each sound of the call
    counts, however faint it is, because some drivers apply the volume before the recording. macOS
    records before the volume, so there the usual limit for sound stays. Else the faint noise of an
    app would keep a forgotten recording open.
  - The sleep of the computer. Only the first 10 seconds of it count.
  - A device that comes back just before the stop. It gets up to 10 seconds more to show that it
    works. A device that has worked for 5 seconds starts the time again.
- A device that fails again and again does not start the time again. Before, a headset with an empty
  battery did that many times per minute, and a silent recording never stopped.
- Except for the faint sound of a call, it is the same on both systems, for a call and in person. The
  change is in core (UPSTREAM-PATCHES.md #44).
- Cost: an in-person recording whose only microphone is away for longer than the limit ends. A
  microphone that comes back later is not recorded.

### D142. On Windows, Margin warns before a silent recording stops
- New fact: core warns about one minute before it stops a silent recording. On macOS it shows a
  notification. On Windows it only prints the text, and Margin has no console. So on Windows the
  first message came after the stop.
- D141 makes this more important: a recording with a lost device now stops too.
- Options for how Margin knows the moment:
  - (a) Count the silence in Margin. That is a second clock, and it can say something else than
    core. Core also leaves out the sleep and waits for a device that comes back.
  - (b) Change core, so that it writes the warning to its log file or gives it to a callback.
  - (c) Hear the warning in Margin. Core gives its text to `tracing` when it decides, and it
    records in the process of Margin.
  - Pick: **(c)**, in `silencewatch.rs`. It is the way that D98 counts the pieces in the worker. It
    needs no change of core and no clock. (b) is better for each host, and is in
    UPSTREAM-PATCHES.md #51.
- The layer runs on the thread that records, so it only keeps the warning. The ticker of the
  recorder shows it up to half a second later.
- The text is "Margin Notes stops recording in 1 minute" and "There was no sound for 30 minutes. To
  keep recording, check that your microphone is on and say something. If not, the recording stops
  and is saved." The minutes come from core. The window shows the same text for 9 seconds, because
  a notification stays away while the window is in front.
- Core warns one time in each silence. After a sound, a new silence gets a new warning.
- On macOS the layer hears nothing, because core shows its own notification there.
- Cost: Margin knows the warning by its text. Tests run the guard of the pinned core and read its
  source, so a new text fails there.
- Not changed: core has more messages that only macOS shows, the reminders after 5, 15 and 30
  silent minutes and the warning before the limit of 8 hours. A reminder that comes again and again
  in a quiet meeting is not calm, and nobody asked for it.

## The rest of pull request 25 (0.0.13)

Each decision in this section comes from pull request #25 (author Sumanth Udupi), ported by
hand onto 0.0.13 with the vendored core of D80. The first line says what differs from the
pull request, which also drew on its last unmerged session (`wip/ship-session-2026-11-28`).

### D69. Ollama summaries ask the model not to think first, through a local forwarder
**Changed by D218 and D225 on 27 December 2026:** a part of a meeting may take 10 minutes, and
the forwarder gives up 5 seconds earlier.

- From pull request 25. Differs: the timeout message suggests the switch only while it is
  off, from the unmerged session.
- New fact: core's Ollama request has no `think` field and a fixed 2-minute limit, also at
  v0.34.2. qwen3.5:4b with thinking off extracts a 13-minute meeting in 42 to 50 seconds.
  With thinking on, Margin's summaries failed on both test meetings.
- Options: tell people to pick another model (the old message), an Ollama Modelfile (it
  cannot set `think`), a core patch, or a forwarder.
- Pick: **a forwarder** (`ollama_proxy.rs`). For one summary or title call, Margin starts
  it on a free local port and points an in-memory copy of the config at it. It adds
  `"think": false` to `/api/generate` and `/api/chat` and passes everything else through.
  It gives up after 115 s, before core's 2 minutes, so a timed-out summary does not leave
  the model busy for the next try. The config file does not change.
- Settings → Summaries → *Answer without thinking first*, on by default, kept in prefs.json.
  When a summary times out with the switch off, the message suggests it. With the switch
  on, it suggests another model or Claude.
- Why not a core patch: the vendored core could take one, but the forwarder already works
  and needs no change to the patch set. Remove the forwarder when core sends `think`.

### D72. A choice of speaker model in Settings → Transcription
**Added on 27 December 2026:** Settings now says two costs. A saved voice of one model does not
match the other, so the user names each person again. Core stops the speaker step after 15
minutes (`DIARIZATION_WORKER_DEADLINE`), and on a slow computer a long meeting can pass it.

- From pull request 25. Differs: none in the choice. Start names the models it still waits
  for, and the download header names the files.
- New fact (benchmark on the core of pull request 25, `209265f`, AMI ES2004a, four
  speakers): the legacy model found 2 speakers and gave the wrong speaker for 37.9% of
  speech. Raising the threshold split voices into 8. Core's `community-1` set found 4 and
  gave the wrong speaker for 14.0%. It took 118 seconds for 17.5 minutes of audio, against
  26.
- Pick: *Speaker model*, Standard (legacy) or Better (community-1). The default stays
  Standard, so no one gets a 32 MB download or slower processing without asking. A change
  starts the download of the chosen set at once, through the existing model download, not
  at the next Record.
- The download header says *Models ready*, or *Downloading* and the labels of the missing
  files, since the speaker files are not speech models. Start refuses with "Margin is still
  getting the <labels> model".
- Margin sets only `diarization.model`. The speaker patches of the vendored core (D80, #54 to
  #57) stay at upstream's defaults.
- Not measured on v0.34.2.

### D70. Settings → Knowledge: the wiki with no model, and a command after each meeting
**Changed by D224 on 27 December 2026:** Margin runs the command, not core, and it runs after the
first summary.

- From pull request 25, with its final review (28 Nov 2026). Differs: the wiki update after
  the first summary runs after the title step, from the unmerged session, so the wiki log
  names the meeting with its final title. The command parser also expands an unquoted `~/`,
  as `sh` does.
- Pick: core's knowledge wiki with `engine = "none"` only. Facts come from the meeting's
  frontmatter. A model would write facts nobody can check against the transcript.
- Core takes decisions and action items from the summary, and Margin's worker runs with
  summaries off (D40). So with a summary engine on, the worker leaves the wiki alone and
  the first summary after processing updates it, with one log entry per meeting. With
  summaries off, the worker updates it with the people only. *Summarize again* does not
  update the wiki, because core appends a log entry on every update.
- When that first summary fails (Ollama not running, a timeout, an empty answer), or the
  meeting has no speech so no summary runs, the app updates the wiki without a summary, as
  the worker would with summaries off. When a *Summarize* click is already writing the
  summary, the first-summary step waits for it (at most 30 minutes) and then updates the
  wiki. Every meeting reaches the wiki once.
- *After each meeting, run this command* sets core's `hooks.post_record`. Save refuses a
  command whose program Margin cannot find: a full path must be an executable file, and a
  bare name must be on Margin's PATH, since core runs the hook with `sh -c` in the worker,
  where a name from an interactive shell fails without a word. The parser reads the first
  word as `sh` does (quotes, backslashes, an unquoted `~/`), or as `cmd.exe` does on
  Windows.
- *Use Margin Desk* fills the command when `~/margin-desk/bin/desk.mjs` and Node are found.
  Node comes from PATH, then Homebrew's `node` and `node@NN` (newest first), then nvm, then
  a login shell, because an app opened from Finder has a short PATH. Both paths are quoted
  for the shell (`shell_word`), so a folder with a space or an apostrophe works.
- Semantic search stays out of Settings. Core's `embed-worker` is not in the app bundle,
  so the switch would do nothing. Margin Desk has its own search.

### D75. A command that Margin refuses stays in the box
- From pull request 25. Differs: none.
- New fact: a refused *Run this command* was cleared from the box. The toast said why, but
  the text was gone. The refusal puts the old value back in the settings, and the box
  followed.
- Pick: `save` answers with the refusal text, or null when it saved. A text box that gets a
  refusal keeps the text, is marked invalid (`aria-invalid`, a red border, the reason below
  the box), and does not follow the settings back. Editing the text clears the mark. Nothing
  is saved until the backend accepts the text. This holds for every text box in Settings.
- The refusal's toast closes when the same setting saves.

### D71. Whisper's prompt echoes are removed from the transcript
**Changed by D230 on 28 December 2026:** title-only lines go only beside a line with the prompt's
fixed words.

**Changed by D226 on 27 December 2026:** a title that came from the spoken words is not used to
find echoes, and a title line that two speakers say stays.

- From pull request 25. Differs: the scrub is its own module (`scrub.rs`), and it runs when
  a job has just finished, by the clean marker of D90.
- New fact (benchmark, 26 Nov 2026): on room tone, keyboard noise and hum, Whisper wrote
  "Silence test. Preserve spelling exactly when hearing." 8 times in 225 seconds. Core gives
  Whisper the prompt "Names and terms that may appear in this audio: <title, names>.
  Preserve spelling exactly when heard." and Whisper reads it back on noise. Digital silence
  gave no text.
- Pick: when a meeting is ready, before the summary, Margin removes transcript lines that
  hold the prompt's fixed words, and title-only lines that occur two or more times. One
  title-only line stays, since it can be real speech. Notes and frontmatter do not change.
  The dev CLI's `process` does the same, so a benchmark measures what the app shows.
- Not measured again on v0.34.2, which changed how core feeds Whisper (D102).

### D90. Lines Whisper makes up on silence are removed, once, and kept beside the meeting
**Changed by D230 on 28 December 2026:** a line in another script stays, and the rules for markers,
credits, half sentences and one-word lines are narrower.

**Changed by D226 on 27 December 2026:** a phrase that a person can say ("Thank you for
listening.") goes only when nothing else real is left, and *Put back* returns a line.

- From pull request 25, with its final review (28 Nov 2026). Differs, from the unmerged
  session: silence phrases are taken out of a line one by one and the line goes only when
  nothing is left (the owner's whole-line rule, below), subtitle credits go at any length, and a clean marker decides which meetings are new. The
  rule of that session for lines in another script (its D95, which clashes with D95 here) is
  not taken: the review's rule for a single short stray line stays.
- New fact (Grug round H2): a 3-second near-silent recording came back as `[SPEAKER_1 0:00]
  [SYSTEM] Продолжение следует...` ("To be continued") and `...of royal descent in zoos
  across the world.`. The meeting got an invented title, a project page and a summary.
- Options: a phrase list only (misses what nobody lists), a model that judges each line
  (slow, and it would run on speech too), or the scrub of D71 with a few rules.
- Pick: the D71 scrub also drops a line when:
  - it is only markers (`[BLANK_AUDIO]`, `(music)`, a bare `[SYSTEM]`).
  - it holds a subtitle credit ("Amara.org", "Субтитры сделал", "字幕由" and others), at any
    length. Nobody says these in a meeting.
  - the whole line is silence phrases ("Thanks for watching", "Продолжение следует", in 12
    languages): case, punctuation and spacing are ignored, every phrase is taken out, and
    not one word may be left. Each Chinese, Japanese or Thai letter counts as a word, since
    those scripts have no spaces. So "Thank you for watching. Please subscribe." goes, and
    "Thank you for listening, any questions?" stays.
  - Owner's pick (1 Dec 2026, #63), over the first rule of this entry, which allowed up to 3
    other words: a cleanup must never remove real speech, and a phrase with even one real
    word around it can be someone talking. The cost is accepted: Whisper lines padded with
    other words ("Thank you for watching. Please subscribe and like.") stay in the
    transcript.
  - it is the meeting's single line in another script (not Indic, not Latin), has at most 6
    words, and the meeting has more than 10 other lines. Two or more such lines are someone
    speaking that language. Indic scripts are mixed into English speech by real speakers,
    so they are never foreign.
  - it is a `...` fragment left in a transcript of 12 words or fewer after something else
    went, or core's trailing-noise marker when no speech is left.
  - "Thank you", "bye" and one-word lines go only when nothing else real is left.
- The `[SYSTEM]` and `[MICROPHONE]` tags are core's capture-source tags on call lines, so a
  line is judged by what follows the tag.
- Every removed line is appended, under a timestamp, to `.<meeting file>.scrubbed.txt`
  beside the meeting: 0600, a regular file only, never through a symlink (`O_NOFOLLOW`), and
  Delete takes it too (D10). When it cannot be written, the meeting is not changed. A
  `processing_warnings` entry (`reason: lines_removed`) gives the count. The frontmatter
  edit goes through `frontmatter.rs`, so keys that core does not know stay.
- When the scrub runs: Stop, a retry and the dev CLI's `queue` write a clean marker
  `<job>.clean` in the drafts folder, and the launch writes one for every job still active.
  `finish` cleans the meeting when it removes the marker. A meeting from before, or one that
  the first poll after launch finds in the archive, has no marker and is never rewritten. A
  meeting that finished while Margin was closed has one, so it is cleaned and summarized at
  the next launch, without a second "Meeting ready".
- Cost: a real "Thank you" as the only thing said is dropped (kept in the sidecar). A real
  line that is only a silence phrase ("Thank you for listening.") is dropped too, and kept
  in the sidecar. A Whisper line padded with other words stays. Whisper sentences that are plain
  English in a longer recording, and credits that are not on the list, are not seen. A job
  that never finishes leaves its marker behind.
- Not measured on v0.34.2 output, which changed decoding (D102). The tests use the text
  fixtures of pull request 25.

### D91. A meeting with no speech says so, and gets no title or summary from nothing
- From pull request 25. Differs: none in the rule.
- When the scrub removed lines and no words are left, Margin writes `status: no-speech` (the
  meeting view explains it), a `processing_warnings` entry (`step: transcribe`, `reason:
  no_speech`), and, for a meeting that had no title at Stop, the title "No speech recorded"
  with its entities cleared. A title that the user chose stays. No summary or title model
  runs, and the meeting still reaches the wiki without a summary (D70).
- The scrub's count gates this, so a transcript that was already empty for another reason
  is not touched here. A meeting core already marked `no-speech` also gets no summary.

### D203. Known gap: the command after each meeting sees the transcript before Margin cleans it
**Closed by D224 on 27 December 2026** for the command. With summaries off, the wiki can still
get people from a transcript that is not cleaned.

- From the unmerged session of pull request 25, where it was D96.
- New fact (code review of pull request 25): core runs `hooks.post_record` (Use Margin Desk)
  in the processing worker, and with summaries off the worker also updates the wiki. Margin
  cleans the transcript later, in the app (D71, D90, D91). So on a silent recording the hook
  and the wiki can read a line that Whisper made up.
- Options: move the cleaning into the worker before core's hook, run the hook and the wiki
  update from the app after the cleaning, or leave it and say so.
- Pick for now: leave it. Both fixes change when the hook runs or patch core's pipeline, and
  need their own test pass. A meeting with a summary already reaches the wiki after the
  cleaning (D70).
- Cost: Margin Desk can make tasks from a made-up line, and with summaries off the wiki can
  get its people. Fix this before the hook is on by default.

### D92. A title is the event's, the user's, or the summary's, and a machine title never ends in "..."
- From pull request 25, with its final review (28 Nov 2026). Differs: a title the user types
  is kept as typed, also with "..." at its end. The pull request also cut it in `set_title`.
  The cut title is written through `frontmatter.rs`, so keys that core does not know stay.
- Verified by reading: Start notes (D67) records under the calendar event's title, so the
  job has a title at Stop and keeps it. Core titles an untitled meeting with the first words
  spoken and cuts it at 57 characters plus "..." (`finalize_title`).
- Renames are not tracked anywhere: `set_title` writes the frontmatter. D59's guard was "the
  title still equals what Stop left".
- Pick: only the automatic first summary of a newly finished meeting replaces a title, and
  only when it is the Stop fallback, core's 60-character cut, or two or more words that are
  the opening words of the transcript. A meeting with a calendar event keeps the event's
  title. *Summarize* and *Summarize again* never rename, since the user may have typed a
  title that matches the opening words. The title is checked again after the model runs,
  and the title call goes through the forwarder of D69.
- Margin cuts a title that core ended with "..." at a word boundary when the meeting is
  ready (also with summaries off), and the library shows it cut. A title from the summary
  loses a trailing "..." or "…".
- Cost: a title typed as the opening words of the speech before the first summary is taken
  for the machine's.

### D81. A Hindi + English model, from a file the user adds
- From pull request 25. Differs: the fallback comes from the vendored core at v0.34.2,
  where #60 was adapted to its decode plan (D80).
- New fact (Hinglish trial, 26 Nov 2026): Trelis/whisper-hinglish-preview (Apache-2.0),
  converted to ggml, loads as a normal large-v3 model in stock whisper.cpp. On FLEURS Hindi
  (25 clips) its WER was 12.1, against 20.8 for large-v3-turbo with language `hi`. It writes
  Devanagari only, English words included.
- Pick: a fourth transcription model, `hinglish`, "Hindi + English (Devanagari)". It is for
  Hindi-heavy calls and is never the default.
  - No public URL hosts the converted file. Margin offers no download: the model is ready
    when `ggml-hinglish.bin` (q5_0, 1.08 GB) is in the models folder. A download attempt says
    where to put the file (`models::fetch`, `local_only`).
  - Margin refuses to select it until `ggml-hinglish.bin` is in the models folder and at
    least 500 MB, so a half-copied file does not count. If the file goes missing, or breaks,
    later, core transcribes with large-v3-turbo if installed, else small (UPSTREAM-PATCHES
    #60). Margin sets `missing_model_fallbacks` only while Hinglish is selected. A missing
    file never blocks the other downloads.
  - While it is selected, the transcription language is `hi`. `save` remembers the language
    from before (`language-before-hinglish` next to config.toml), and gives it back when
    another model is chosen.
  - Rolling transcription is off with it (`corecfg::rolling_supported`). Rolling pieces must
    come from the final pass's model, and this one cannot keep up live.
  - The live transcript uses Balanced (`small`), as with Best.
- The model is not on the speech model buttons in Settings or setup, as in the pull
  request. Settings and setup add it with a file chooser beside them (D204).
- Not measured on v0.34.2.

### D83. Hinglish: which language each model runs with, and what the notices say
- From pull request 25. Differs: none in the rule.
- New fact (review of D81, 27 Nov 2026): core read `transcription.language` (`hi`) where the
  Hinglish model never runs: the live transcript, which uses `small`, and the process trace
  of a meeting that fell back. Core skips a fallback that fails to load, and a broken file of
  500 MB or more passes Margin's size check.
- Rule in core (UPSTREAM-PATCHES #60): while `missing_model_fallbacks` is set, `language`
  belongs to `transcription.model` alone. Every other whisper model, a fallback or the live
  model, runs with `missing_model_fallback_language`, which Margin sets to the user's
  language from before Hinglish (auto-detect by default).
- Notices:
  - At Start, with the file missing or under 500 MB: "Hindi + English model file is missing
    or unreadable", "This meeting uses another installed model, language <name>." It names
    no model, since only core knows which one loads. With no fallback installed, Start
    refuses and says where the file goes.
  - After processing: core writes `{step: transcribe, reason: model_fallback, message: "used
    <model> because hinglish missing|empty|failed to load"}` into the meeting file. With
    "Meeting ready", Margin shows "Hindi + English model failed to load" (or "file was
    missing", "file was empty") and "This meeting used <model>." Like "Meeting ready", it
    comes once.
- Summary and title: after a fallback they follow the language the fallback ran with, read
  from the meeting's `model_fallback` record (core's resummarize, and Margin's title step).
- Gap (UPSTREAM-PATCHES #60): a meeting built only from accepted rolling spans has no
  record. With Hinglish, rolling is off, so this gap does not apply to it.

### D82. Meeting chunks and text conditioning: the settings exist, the values are pending measurement
- From pull request 25. Differs: the values stay at core's defaults (4.0, 0 ms, conditioning
  on) until they are measured again, and the rolling cutter asks core's plan for its cuts
  (D102) instead of a copy of the chunker.
- Why not the pull request's values: it measured 2.5 / 300 ms and `n_max_text_ctx = 0` on
  core `209265f` (AMI ES2004a and TS3003a: WER 26.6% / 26.2% down to 21.8% / 20.5%).
  v0.34 changed what the chunker feeds Whisper (decode groups, the lost-speech guard, echo
  suppression, D102), so those numbers do not hold for v0.34.2.
- Pick for now:
  - `corecfg::MEETING_CHUNKING` holds the noise multiplier and the pad, one pair, at core's
    defaults (4.0, 0 ms). `NO_TEXT_CONTEXT` is off. `pin_transcription_defaults` writes
    them only over core's own defaults, so a value set in config.toml stays.
  - `n_max_text_ctx = 0` applies only while the vocabulary store is empty, when it is on.
    whisper.cpp feeds the initial prompt through the same buffer as the earlier text, so a
    0 also drops the vocabulary and the name and title hints (UPSTREAM-PATCHES #52). The
    pull request saved its 0 into config.toml, so a 0 counts as Margin's value and follows
    the setting. Any other number is the user's.
  - `piece_cut::chunking` is `MeetingChunking::from_config` of the job's config, so rolling
    pieces are cut with the chunking that the final pass uses.
- New fact (synthetic speech in the piece_cut tests, 1 Dec 2026): with a 300 ms pad, every
  piece still ends at a cut of the whole stem's padded plan, but core accepted only 2 of 7
  pieces. With core's defaults it accepts all of them. Before padding goes on, the span
  check of UPSTREAM-PATCHES #61 must be measured on real recordings, or rolling work is
  thrown away at Stop.
- Measurement (7 Dec 2026, 12:55 to 15:45 IST, scored at 15:55): the runs are done and
  scored. Each of 10 runs (5 variants on AMI ES2004a, 17.5 min, and TS3003a, 25.1 min) went through the
  release build's `margin --dev process` in its own sandbox: `large-v3-turbo`, no summary,
  `community-1` with `write_rttm = true`. The transcripts (`.md`) and raw segments
  (`.diarization.rttm`) are kept under
  `/private/tmp/claude-501/s/413589561194/scratchpad/measure/out/<variant>/`, with each
  run's config and log under `measure/sbx/<variant>-<meeting>/`. A later session scored
  each variant folder with Margin Desk's `bench/run.mjs --ami <AMI annotations> --meetings
  <variant folder>` (its normaliser drops fillers and expands contractions, and leaves
  numbers as they are).

  | Variant | Settings | Applied? |
  |---|---|---|
  | base | 4.0 / 0 ms / conditioning on | yes |
  | c25p300 | 2.5 / 300 ms | yes, transcripts differ from base on both meetings |
  | c3p300 | 3.0 / 300 ms | yes, transcripts differ from base and from c25p300 |
  | ctx0 | `n_max_text_ctx = 0` | **no**, transcripts are identical to base |
  | c25p300ctx0 | 2.5 / 300 ms and 0 | **no for the 0**, transcripts are identical to c25p300 |

  - New fact (EVIDENCE: transcripts compared line by line, `pin_transcription_defaults`
    read): a 0 in config.toml never reaches Whisper while `NO_TEXT_CONTEXT` is off. The
    pin counts a 0 as Margin's own value and puts it back to core's default in memory,
    and config.toml keeps the 0, which hides it. So `ctx0` and `c25p300ctx0` measured
    base and c25p300 again, and say nothing about conditioning. Measuring it needs a
    build with `NO_TEXT_CONTEXT = true`.
  - Counts in the transcript sections (EVIDENCE, `wc`, not WER): ES2004a 197 lines
    (base), 182 (c25p300), 181 (c3p300); TS3003a 227, 245, 246. Padding changes how the
    speech is cut, as the pull request said, so the scores can differ.
  - Wall time per run, 478 s to 959 s, is not comparable between variants: the load
    average on this Mac went from 3 to 150 while other agents compiled. The first attempt
    inside the Bash sandbox crashed at once (Metal could not allocate a buffer), so every
    run was made outside it.
  - Scores (EVIDENCE, `bench/run.mjs`). WER over 2676 (ES2004a) and 2521 (TS3003a)
    reference words, content WER without backchannels, and RTTM strict DER with UNKNOWN
    dropped:

    | Variant | WER ES2004a | WER TS3003a | Pooled WER | Pooled content WER | RTTM strict DER ES2004a / TS3003a |
    |---|---|---|---|---|---|
    | base | 26.9% | 26.9% | 26.9% | 25.2% | 32.2% / 33.3% |
    | c25p300 | 25.0% | 23.7% | 24.4% | 22.5% | 32.2% / 33.3% |
    | c3p300 | 25.3% | 24.8% | 25.1% | 23.2% | 32.2% / 33.3% |

    `ctx0` and `c25p300ctx0` score the same as base and c25p300, because their transcripts
    are the same. The RTTM files of every variant are byte for byte the same as base:
    diarization reads the whole stem and does not use the chunker, so DER cannot move.
    Padding cuts deletions (TS3003a: 403 to 282) and adds insertions (73 to 129).
  - The runs are deterministic: the two pairs that ran the same settings (ctx0 and base,
    c25p300ctx0 and c25p300) wrote the same transcript on both meetings. So the gain of
    c25p300 (1.9 and 3.2 points) is not noise between runs. It is still 2 meetings of 1 corpus.

  Decision: no change yet, the values stay at 4.0 / 0 ms / off. Against the rule fixed
  before the scoring, c25p300 passes the WER leg (better on both meetings) and the DER leg
  (no change). It does not pass the padding leg: the live rolling check that shows no loss
  (the span check of UPSTREAM-PATCHES #61) was not run, and the 1 Dec synthetic test above
  lost 5 of 7 rolling pieces with a 300 ms pad. c25p300 is the candidate. It goes in when
  that check passes on real recordings. Conditioning needs its own runs on a build where
  the setting applies.
- To do: run the live rolling check with c25p300 and set the pair from it. Measure
  conditioning on a build with `NO_TEXT_CONTEXT = true`, set the switch from the result, and
  add the line under *Names and words to spell right* that the word list turns conditioning
  back on.

### D204. The Hindi + English model gets a file chooser in Settings and setup
- New fact (owner, 1 Dec 2026, #62): with D81 the model worked only from a file copied by
  hand into the models folder, and was chosen by editing `config.toml`. Nobody finds that.
- Options: a fourth speech model button (it would need a download that does not exist, and
  the setup control has room for three), a hidden setting, or a row with a file chooser
  beside the speech model buttons.
- Pick: a row under the speech model buttons in Settings → Transcription, and a line under
  *Transcript quality* in setup. Both use the dialog plugin Margin already has.
  - The row shows the file's state: *Not added*, *Ready* (or *Ready. In use.*), or that the
    file is not a whole model. *Choose file…* opens the chooser, and *Use it* selects a
    ready model. Choosing a good file also selects the model.
  - `add_local_model` checks the chosen file before it writes anything: a regular file, at
    least 500 MB (D81), and starting with ggml's magic number, which whisper.cpp checks
    first when it loads a model. It copies the file to `ggml-hinglish.bin.part` in the
    models folder and renames it at the end, so a refused or broken copy never replaces a
    working file and never counts as installed. The original stays where it was.
  - The installed check of D81 now asks for the magic number too, so a large file that is
    not a model is not taken as ready and the D83 fallback runs at Start instead.
- Cost: a 1 GB copy uses that much disk again when the source is on another volume. APFS
  clones it on the same volume. A file with the right header but a broken body still
  passes, and core's fallback (D83) catches it at load.

### D205. Hold skips the held time: the recording and its times leave out the gap
**Added by D228 on 27 December 2026:** a reminder every 10 minutes while on hold.

- New need (owner, 6 Dec 2026): pause a recording during a private stretch of a meeting and
  go on after it, from the chip, the live view and the menu bar.
- Options: keep wall-clock time (write silence for the held span, so every time in the
  transcript is a real clock time), or skip the held span (write nothing, so the recording
  is the recorded time only).
- Pick: skip the held span, and say so in the note.
  - EVIDENCE (read): core's meeting duration is the audio duration (`pipeline.rs`
    `format_duration_secs(audio_duration_secs)`), and rolling transcription measures
    `recorded_secs` from the samples in the file. Writing silence would make a 15-minute
    hold 15 minutes of audio that Whisper decodes, that rolling work transcribes, and that
    counts in the duration. Skipping keeps all three true with no change to them.
  - Core (UPSTREAM-PATCHES #63): `set_capture_held(true)` makes the writer drop the
    samples it gets. In the dual-source mixer the held slots are not written for either
    stem, so voice and call audio stay aligned. The silence and call-ended checks of the
    safety guard do not count held time, and the time and disk limits still apply.
  - The capture streams stay open while held, so Resume is instant and no device is
    reopened. The level shows 0 and the call audio alerts are hidden while held.
  - Margin's clock (`recorded_secs`) is wall time minus the held time, so the chip, the
    live view and the tray show recorded time, which matches the file. The capture watch
    gets `resumed`, so a long hold is never taken as a stall.
  - The note gets a *## Held* section before the transcript, one line per hold: "10:32 to
    10:47 (15 min). Not recorded. The transcript goes on at 12:30." The wall times and the
    recording time where it goes on are written by `capturelog.rs` when the job finishes.
  - Snap is refused while held.
- Test: `capture::tests::a_held_capture_writes_no_slots_and_keeps_the_stems_aligned`,
  `the_writer_pump_writes_nothing_while_held`, `a_held_turn_counts_no_silence`,
  `recorder::tests::the_clock_skips_the_time_on_hold`,
  `capturewatch::tests::a_resume_after_a_long_hold_is_not_a_stall`, and the capturelog
  tests of the Held section.
- Cost: a transcript time is recording time, not clock time, after a hold. The Held section
  is the map back. A stop while held closes the hold at the stop.

### D206. Mute the microphone of a call, without the silent-microphone warning
**Changed by D228 on 27 December 2026:** Margin shows the state of the sentinel, not its own copy.

- New need (owner, 6 Dec 2026): mute only my side of a call mid-call, flippable.
- Pick: reuse core's mute. Core already had it: `streaming::set_mic_muted_with_sentinel`
  writes `~/.minutes/mic_mute`, and the dual-source mixer zero-fills the voice stem while
  the sentinel is there, so the mic stem gets digital silence and the call audio goes on.
  Margin clears the sentinel at every Start, so a mute never carries into the next meeting.
  - Calls only. In the room there is one stem, so a mute would be a hold with worse
    wording. The command says "Mute works on a call. To pause a meeting in the room, use
    Hold."
  - The D68 check (`capturewatch.rs`) asks for no mic peak while muted, and muting takes
    back a warning already shown. After Unmute it waits its full 30 s window again before it
    can warn, so the mic gets time to deliver.
  - The core watchdog of D209 counts digital zeros before the mute fill, so a mute never
    restarts the mic.
  - Shown clearly: a struck mic on the chip face and a pressed Mute button, a red Unmute
    in the toolbar, *Unmute* in the menu bar.
- Test: `capturewatch::tests::a_muted_microphone_never_warns`.

### D207. Screen snapshots: a Swift helper with ScreenCaptureKit and Vision
**Changed by D222 on 27 December 2026:** the pictures and their text stay in Margin's own
folder, and `--meeting` replaces `--apps`.

- New need (owner, 6 Dec 2026): keep what was on the shared screen, with its text, in the
  note.
- Pick: `margin-screens`, a Swift helper built by `build.rs` like `calendar-events`, shipped
  as an `externalBin`. New dependency: none beyond Apple's own frameworks
  (ScreenCaptureKit, Vision, CoreGraphics), and the helper is allowed by the brief.
  - It picks the frontmost normal window not owned by Margin (`--exclude-pid`), larger than
    a toolbar, optionally only of the call apps (`--apps`). It captures it with
    `SCScreenshotManager.captureImage`, writes a PNG, runs `VNRecognizeTextRequest` at the
    accurate level, and prints one JSON line (sorted keys). `--hash-only` returns only a
    64-bit difference hash of a small thumbnail and writes nothing.
  - Snap on the chip and the toolbar takes one now. The images go to
    `drafts/screens-<start>` during the recording and move to `<meeting>.screens/` beside
    the meeting file when it is written. The note gets a *## Screens* section before the
    transcript: time, app and window title, "At m:ss in the recording.", the image, and the
    recognized text quoted.
  - Snapshots follow the meeting's audio retention: `audio_cleanup` removes the screens
    folder with the audio, and a meeting's files (`library::meeting_files`) include it, so
    Move to Trash takes it.
  - The QA bridge refuses `snap_screen`, since a snap can raise the Screen Recording
    prompt. screenshare.rs (hiding Margin's own windows from a share) is unchanged, and the
    helper never picks a Margin window.
- Test: `screens::tests` (JSON answer and hash parsing, the auto policy, image names),
  `capturelog::tests` (the Screens section, links, insert and replace, moving the images),
  `screens-tests.swift` with swiftc (window choice, the difference hash, argument parsing,
  the JSON answer, reading order). The OCR and capture themselves were not run: that would
  capture this Mac's real screen.
- Cost: a browser-based call (Meet in Chrome) matches auto-capture only when the browser is
  in the call apps list. Snap works on any window.

### D208. Screen Recording is asked for only when needed, and auto-capture is off by default
**Changed by D222 on 27 December 2026:** the window that auto-capture takes, and where the
pictures are.

- Pick: Margin asks macOS for Screen Recording on the first Snap, or when *Snap the shared
  screen when it changes* is turned on in Settings, never at setup or Start. Settings →
  Permissions shows the state with a Screen Recording row.
  - `CGPreflightScreenCaptureAccess` first. When it says no, `CGRequestScreenCaptureAccess`
    runs once, and Margin says to allow it in System Settings and reopen Margin, since macOS
    applies the grant at the next launch.
- Auto-capture: off by default. Every 10 s the helper hashes the frontmost call window. A
  snapshot is kept only when at least 20 s passed since the last kept one and at least 10 of
  the 64 hash bits changed, so a moving cursor or a talking-head video does not fill the
  folder. Turning it on or off mid-call takes effect within 10 s.
- Test: `screens::tests::auto_capture_keeps_a_changed_screen_at_most_every_20_seconds`,
  `the_errors_say_what_to_do`.

### D209. B7: a Bluetooth headset left the mic stem silent for a whole call
- Report (owner, Sony WH-CH720N, 75-minute call): the mic stem was silent throughout and the
  D68 warning showed.
- EVIDENCE (read and measured):
  - D68's facts: the mic stem peaked at 0.002 for the whole call. That is a faint signal,
    not digital zeros, so the stream was delivering.
  - cpal 0.18.2 on macOS pauses the stream and reports `StreamInvalidated` when the
    device's nominal sample rate changes (what a headset does when it switches from A2DP to
    HFP for a call), and `DeviceNotAvailable` when the device goes. Core's `resample.rs`
    takes those as fatal, sets `has_error()`, and the dual loop restarts the streams.
  - A pinned voice device (Margin passes the mic from Settings as `sources.voice`) ignores
    default-device changes, so the device monitor never moves it.
  - A voice stream that stops delivering freezes `safe_slot` (the minimum of the two
    sources), so no file grows. Before this change nothing restarted it.
- INFERENCE: the headset's HFP route, or macOS voice processing on it, left an open stream
  delivering a near-silent floor. A rate change would have restarted core's streams, so it
  was not one of the error cases above.
- UNKNOWN: the actual cause. To check in the owner's capture log: `voice_source_restarted`,
  the "stopped delivering audio" warning, and "zero-stuffed".
- Fixes the code can make:
  - Core (UPSTREAM-PATCHES #64): a voice watchdog in the dual loop restarts the capture
    streams when the mic source lags 8 s behind the call audio (stalled) or delivers 10 s of
    digital zeros. It waits 30 s after a restart, doubles up to 10 min, and resets after
    60 s healthy. Each restart is logged as `voice_source_restarted`.
  - Margin: when D68 warns about a silent mic during a call, it asks core for one restart
    (`capture::request_source_restart`). That covers the faint-floor case, which neither
    digital-zero nor stall checks see.
- Test: `capture::tests::the_slots_measure_a_stalled_and_a_zeroed_voice_source`,
  `the_voice_watchdog_restarts_and_backs_off`.
- Not done: a restart reopens the same pinned device, so it cannot fix a headset whose mic
  route macOS gives only a floor. If the log shows restarts with no change, the next step
  is to offer the built-in mic in the warning, which D68's *Change microphone* already
  points to.

### D210. One resident Ollama brain model, kept in memory by the forwarder
**Changed by D225 on 27 December 2026:** the model stays 10 minutes, not 30, and leaves when a
recording starts.

- New fact (owner, 6 Dec 2026): the brain is a resident Ollama model, not Apple's on-device
  model. Core's summary calls (`summarize.rs` `/api/generate`, three places) send no
  `keep_alive`, so Ollama unloads the model 5 minutes after each call. Core's prewarm
  (`ollama.rs`) sends `"10m"`, and Margin does not call it.
- Options: a core patch for a `keep_alive` key, Margin's own prewarm call before each
  summary, or the D69 forwarder for every Ollama call.
- Pick: **the forwarder for every Ollama call.** `ollama_proxy::route_ollama` now starts it
  whenever the summary engine is Ollama, not only when thinking is off. It adds
  `"keep_alive": "30m"` to `/api/generate` and `/api/chat`, and `"think": false` only while
  *Answer without thinking first* is on. A key that the caller sets stays.
- Why 30 minutes: one meeting makes up to three calls within minutes (summary, title, a
  Summarize click), and meetings of a normal day often follow each other within half an
  hour. A longer value holds several GB of memory through an idle afternoon. Core's 10
  minutes runs out between two meetings.
- One choice: Settings → Summaries → *Ollama* and its model write `summarization.engine`
  and `summarization.ollama_model`, which every Ollama call reads (summary and title). Ask
  has no local mode (`chat.rs` runs only the `claude` CLI), so there is nothing else to
  write.
- State: a *Model* row shows *Not downloaded*, *Ready* or *Loaded*, from Ollama's
  `/api/tags` and `/api/ps` (`brain.rs`), and checks again every 15 seconds while
  Settings is open. *Download* calls `/api/pull` for the model shown. Nothing downloads
  without that click. A name that is not an Ollama library name is refused before the call.
- The knowledge engine stays `"none"`. Core accepts `"ollama"` there, but
  `knowledge.rs` `write_authorized_meeting` has only a comment for that path ("Phase 2 …
  Not implemented yet"), so a model choice would change nothing. D70's reason holds too:
  a model would write facts that nobody can check against the transcript.
- Gap: the Download button waits for the whole pull and shows no progress. Ollama's
  streamed progress is not read.

### D211. Margin reloads when another app changes a meeting file
- New fact: the meetings folder is often a Google Drive or iCloud folder, and Obsidian and
  the minutes CLI write the same files. Margin read a file again only at window focus, so
  a change from a sync showed late, or never while the window kept focus.
- Options: poll every few seconds, or watch the folder. Margin already has `notify` 8.2.2
  in the lock, through minutes-core, so watching adds no new code to the build.
- Pick: **watch the folder** (`fswatch.rs`), recursively, and report a meeting file (a
  visible `.md` file at the depth the library reads) once it has been quiet for 600 ms, or
  after 3 s for a file that never goes quiet. The page gets `meetings-changed` with the
  changed and removed paths. The library reads again. The open meeting reads again, or,
  with unsaved notes, shows *Changed on disk. Reload?* and saves the notes only in a draft
  until you answer: *Reload* drops the unsaved notes, *Keep mine* saves them over the file's
  notes section. During processing or a summary the view leaves the change to those, which
  reload it themselves. A removed open meeting closes.
- A save compares the file with what the view loaded (`library::Loaded`), not only with
  Margin's own writes, because that table is empty after a start. When another app changed the
  notes, nothing is written and the view asks. When it changed another part, the save keeps
  that part and the view reads the file again. When nobody can answer (you leave the meeting,
  or a draft waits at launch or at the end of a summary), the file gets both texts.
- Margin's own saves: `fsutil::write_atomic` records a hash of each file it writes, and a
  summary records the file that core wrote. A change whose file still has that hash is
  dropped. A hash, not a time window, so a sync client that rewrites the file a second
  after Margin's save still reaches the page. Temp files are hidden names and never count.
- The watcher checks every 5 seconds that it watches the folder in the settings, and moves
  when the folder changes.
- `notify` goes into Margin's Cargo.toml at "8.2", the release minutes-core already locks.
- Not measured: how a large Drive folder behaves with FSEvents. The library list cache
  (by size and time) keeps the reread cheap.

### D212. Sync conflict copies: a badge, a compare, and keep one
**Changed by D227 on 27 December 2026:** the date and the recording must match too.

- New fact: Google Drive keeps both versions when a meeting file changes on two computers:
  `<name>.md` and `<name> (1).md`, then ` (2)`. Margin listed both with the same title,
  and nothing said which was which.
- Pick (`conflicts.rs`): a file is a conflict copy when its name ends in ` (N).md`, N from 1
  to 99 with no leading zero, and `<name>.md` is beside it. A numbered name with no
  original is a real name ("Plan (2)"). The check runs at each read of the library and the
  meeting, not from the list cache, because the original can go.
- The library row says *conflict copy*. The meeting view says *Conflict copy* and offers
  *Compare*: both files in full, side by side, with their change times, and the parts that
  differ (the frontmatter, and each section by heading).
- *Keep the original* moves the copy to the Trash. *Keep this copy* moves the original
  `.md` to the Trash and renames the copy to the original's name, so the audio, the job
  record and links still find the meeting. Only the `.md` goes: the audio belongs to the
  meeting that stays. Each asks first. The Trash step comes before the rename, so a failed
  rename leaves both texts: one in the Trash, one under the numbered name. Nothing is
  deleted for good (D10).
- Not done: iCloud's `<name> 2.md` form. Its rule differs, and no copy was seen to check it.

### D213. Audio can stay on this Mac while transcripts go to Drive
- New fact (owner, 6 Dec 2026): audio stays local, transcripts go to Drive. Core writes the
  audio beside the meeting file (`<meeting>.wav` or `.mov`, and its voice and system
  stems, `capture::meeting_audio_artifact_paths`), so a synced meetings folder uploads
  every recording, about 100 MB an hour.
- Options: a second output folder in core (a patch to every place that finds audio beside
  the file), a link instead of a move (a synced folder follows some links), or a move after
  the meeting is ready, with the new place in the frontmatter.
- Pick: **a move after the meeting is ready** (`localaudio.rs`), behind *Keep audio on this
  Mac* in Settings → General, off by default and kept in prefs.json.
  - When a job that this Margin just finished is complete, the recording and its stems
    move to `<audio folder>/<same relative path>`, and the meeting's frontmatter gets
    `local_audio: "<path>"` as its last key, under the file lock. The other keys keep
    their bytes, and a summary keeps the key (D24, unknown keys). A move across volumes
    copies, keeps the change time, checks the length and then removes the source.
  - The audio folder must stay after an uninstall. On a Mac it is `audio` in Margin's folder,
    which only the Homebrew `zap` touched, so `zap` leaves it out. On Windows the Store
    deletes `%LOCALAPPDATA%\Margin`, so it is `%USERPROFILE%\Margin Notes Audio`.
  - A small file in the audio folder names a move that has begun. After a quit in the middle,
    the next launch puts the files back beside the meeting or finishes the move.
  - The meeting plays the moved file, and Move to Trash takes it with the meeting. A
    `local_audio` path outside Margin's audio folder is ignored, so a synced file cannot
    make Margin play or delete anything else. A move of the meeting to another folder leaves
    the audio where it is, so it does not come back into a synced folder.
  - *Keep audio* applies to the moved files with the same switch and days as core's
    cleanup (`auto_cleanup`, `successful_audio_days`), by the recording's change
    time. These files go to the Trash. A meeting with `audio_retention: pinned` or
    `keep_audio: true` keeps its audio. Audio stays too when no meeting that Margin can read
    names it, because then nobody knows if it is pinned.
  - The voice embeddings sidecar stays beside the meeting: *Remember this voice* reads it
    there, and it is a few KB.
- Not done: meetings recorded before the switch was turned on keep their audio where it
  is. Reprocessing a meeting from its moved audio is not tested. Another computer that
  syncs the folder sees the `local_audio` key and no audio, and plays nothing.

### D214. Settings → Knowledge → Review: Accept, Edit or Reject, and merges on a click
**Changed by D222 on 27 December 2026:** Review does nothing while folders are in use.

- New fact: core counts the facts below `min_confidence` ("strong") and drops them, for
  example "Mentioned in meeting" for a person who was discussed. Its name clustering
  (`entity_cluster`) finds likely duplicates but is private, and core has no merge.
- Options: keep a review list in Margin and write the wiki itself (a second writer beside
  core's provenance manifest, which would retract Margin's lines as unowned), or a core
  patch that keeps the list and applies decisions inside core's own authorized write.
- Pick: **the core patch** (UPSTREAM-PATCHES #65). Margin sets `knowledge.review` with the
  wiki switch, and only calls core: `pending`, `decide`, `suggest_person_merges` and
  `merge_people`.
  - Settings → Knowledge shows *Review* while the wiki is on: each fact with its person and
    date, and *Accept*, *Edit* (then Accept with the new text, one line) and *Reject*.
    Accept writes the fact at Explicit, because a person confirmed it.
  - *Maybe one person* lists names from the library's attendees that core finds alike.
    *Merge <name>* files that person's facts under the first name and refreshes the
    meetings that name them. Nothing merges without the click.
- Gaps: a merge cannot be undone from the app. A merge matches people by core's slug of
  the name, so a name that core resolves to another slug is not merged. Decisions are kept
  by a hash of the source, the person and the fact text, so a fact whose text changes
  comes back for review.

### D215. Search by meaning: core's embed worker as a helper, off until you turn it on
- New fact: core has semantic search (`semantic`, `semantic_search`) that runs
  EmbeddingGemma through a separate helper, `minutes-embed-worker`. The helper is upstream's
  `crates/embed-worker`. Its build downloads and builds a pinned llama.cpp (tag b11889)
  with cmake. A release build here took 2 m 34 s and gives a 10.7 MB binary. The model is
  309,855,520 bytes, and core checks its sha256 when it installs it.
- Options: bundle the helper through tauri's `externalBin` now, or ship the code with the
  helper found through `MINUTES_EMBED_WORKER` or beside the app binary, and ask first.
- Pick: **ship the code, ask before bundling.** C5 needs the maintainer's approval,
  because bundling adds a native llama.cpp build (cmake and the network at build time) to
  every release and about 11 MB to the app.
  - `scripts/build-embed-worker.sh` builds the helper from the upstream commit that
    `vendor/minutes-core/Cargo.toml` names, into `src-tauri/binaries/` under the sidecar
    name. `tauri.conf.json` does not list it, because tauri then needs the file for every
    build (INFERENCE from the two Swift sidecars, which are listed and always built).
    Approval means one more `externalBin` line and a step in the release build.
  - Settings → Knowledge → *Search by meaning* is off by default. The model downloads only
    from its Download button, and a good download turns the switch on. The switch refuses
    to turn on without the helper and the model, and says which is missing.
  - With the switch on, Margin brings core's index up to date at start, after each meeting
    is ready and after another app changes a meeting file (D211). Core keeps one helper
    process warm for all searches. The index and the model stay on this computer.
- Tested: core's two real-worker tests pass with the helper built here and the downloaded
  model (`real_worker_ranks_the_meant_document_first`,
  `real_sync_and_search_follow_content_and_sensitivity`). Margin's own path from the
  switch to a fused result is tested with a fake meaning list, not with the real helper.
- No new dependency in Margin's Cargo.lock: `semantic` and `semantic_search` are already in
  the vendored core.

### D216. Hybrid search: word hits and meaning hits by reciprocal rank fusion
- New fact: Margin's word search is a substring search over whole files (D79, D93), not
  core's FTS5 index. Core's semantic search gives a list ranked by cosine similarity.
- Pick: **reciprocal rank fusion** with k = 60: score = sum of 1 / (k + rank) over the
  lists that hold the meeting (Cormack, Clarke and Büttcher, "Reciprocal Rank Fusion
  outperforms Condorcet and individual Rank Learning Methods", SIGIR 2009). Ties keep the
  word list's order. RRF needs only ranks, so the two scores never have to be on one scale.
  - The word side is Margin's substring search, with the typo search and the *Showing
    results for* line unchanged. A meeting found only by meaning shows *by meaning*, and
    the sidebar then shows one *Best matches* group in fused order in place of the date
    groups. Word hits keep their excerpts.
  - Meaning hits are the top 10 above a cosine floor of 0.3. The floor is not measured on
    real meetings. It only keeps unrelated meetings out of a short library.
  - With the switch off, or with no helper or model, search is word search only, as before.

### D217. A 27-minute meeting on resident Ollama: the summary ran, but its context is 4096 tokens
**Changed by D225 on 27 December 2026:** the window follows the size of the part, from 8192.

- New fact (7 Dec 2026, EVIDENCE unless marked): AMI IS1003b, 27 min 26 s, 4 speakers, run
  through the release build in a sandbox. Transcription `large-v3-turbo`, speakers
  `community-1`, then the summary the way the app makes it (`margin --dev process` with the
  summary off, then `--dev summarize <md> ollama`, so the D69 forwarder sends
  `"think": false`). Model `qwen3.5:4b` on resident Ollama 0.32.14.

  | Stage | Time | Machine load average (1 / 5 / 15 min) |
  |---|---|---|
  | Transcribe | 315 s | 6.1 / 32.6 / 56.5 at start |
  | Diarize | 115 s | |
  | Save | under 1 s | 21.2 / 46.1 / 54.9 at the end |
  | Summary | 105 s | 17.0 / 43.9 / 54.0 at start, 48.8 / 45.3 / 53.2 at the end |
  | Whole pipeline | 430 s transcript, 535 s with the summary | |

  The Mac was shared with other agents compiling, so every time is slower than an idle
  machine would give. Audio 1646 s: transcript and speakers at 0.26 of real time.
- The transcript: 2899 spoken words (317 lines), 15453 characters without labels, 20473
  with the `[SPEAKER 0:00]` labels. The speaker model found 8 voices where the meeting has 4,
  and 92 of 295 segments stayed UNKNOWN, which is the known state of D72, not this
  decision's subject.
- Token size. The estimate the brief asked for, words x 1.3, is 3770 tokens
  (**an estimate**). Ollama's own count of the text with labels (`prompt_eval_count`, one
  call each, nothing generated): 2000 characters 763 tokens, 6000 2081, 10000 3454,
  20473 characters (the whole transcript) 7032 tokens. So labels and timestamps make it
  about 1.9 times the words x 1.3 figure, roughly 2.9 characters per token, not 4.
- Context. `ollama show qwen3.5:4b` says 262144, the model's limit. While the summary ran,
  `ollama ps` said **CONTEXT 4096** (a sample every 5 s, all the same), Ollama's default,
  because core's `/api/generate` request sets no `num_ctx` and Margin's forwarder only adds
  `think`.
- What follows:
  - Core cuts the transcript into chunks of `chunk_max_tokens` = 4000, counted as 4
    characters per token (16000 characters), and summarizes each chunk in its own request,
    then joins the answers (vendored `summarize.rs`, `build_prompt`,
    `summarize_with_ollama`). It does not shorten a chunk for the model's real context.
  - At 2.9 characters per token a 16000-character chunk is about 5500 tokens, over 4096.
    Ollama then drops part of the prompt: asked for 16000 and for 20473 characters with
    the default context, it evaluated 2050 tokens both times, and with `num_ctx` 16384 it
    evaluated all 7032. The cause of the cut is INFERENCE (no server log was available),
    the equal counts are EVIDENCE. So this meeting's transcript, 20473 characters, goes in
    two chunks (INFERENCE: the Ollama path logs no chunk count) and the first one loses
    part of its text unseen.
  - Chunking exists, so a long meeting does not need a new chunked mode. What it needs is
    chunks that fit: either `num_ctx` in the forwarder's body (it already rewrites the
    JSON), or a smaller `chunk_max_tokens` for Ollama. The time of one chunk was about
    half of the 105 s here (INFERENCE, 2 chunks), well under the forwarder's 115 s limit.
    A 90-minute meeting is about 70000 characters, 5 chunks, 4 to 5 minutes at this load,
    and every chunk must finish in 115 s on its own. A slower model or a loaded machine can
    fail a chunk, and the whole summary with it.
  - Each chunk is summarized alone and the answers are joined, with no merge pass. The
    output of this run read as one summary, but it said "in this segment", the words of a
    chunk. UNKNOWN how it reads at 5 chunks.
- Pick: nothing changed in code. The numbers above stay here so the next change is made on
  them. Follow-up to decide: add `options.num_ctx` (16384 holds 7032 tokens with room) to
  the body that `ollama_proxy.rs` rewrites, and measure a 60-minute meeting. The output of
  the run is at
  `/private/tmp/claude-501/s/413589561194/scratchpad/measure/out/b3/summarized.md`.
- Follow-up done (7 Dec 2026, on `feature/v2-integrated`): the forwarder now adds
  `options.num_ctx` = 16384 (`ollama_proxy::NUM_CTX`) to every request that has none, and
  keeps a caller's own `num_ctx` and other options. Unit tests pass (EVIDENCE). Not yet
  re-run on a real meeting with `ollama ps` (UNKNOWN whether the 16384 window costs more
  time or memory on this Mac). The 60-minute measurement is still open.

### D218. A summary is tried again, in the background, until it is written
**Changed by D229 on 28 December 2026:** a new meeting is in the queue from the start of its first
summary, and the limit of 150 words is gone.
**Changed by D224 and D225 on 27 December 2026:** a part is asked for 2 times at most, and only
after a lost connection or a 5xx. The command of Margin Desk starts after the summary.

- Report (owner, 19 Dec 2026): "look at all the meetings recorded on Margin, see how many
  failed summary creation, have summary creation automatic after the meeting end".
- EVIDENCE, the meetings folder on 19 Dec: 42 meetings Margin recorded since 24 Nov (the 15
  `-granola.md` notes are imports). **8 have a summary, 34 do not**: 30 `transcript-only`
  and 4 `degraded`. 32 of the 34 have 300 words or more, most of them meetings of 20 to 98 minutes. The other 2
  have under 300 words. Margin's log lists 66 Ollama summary runs from 24 Nov to 19 Dec and 9
  `summarization complete`. So the summary already ran by itself after every meeting
  (`summaries::summarize_in_background`); it had one try, and it failed.
- Why it failed (EVIDENCE: core's source, Ollama's log, one measured chunk):
  - Core sends each chunk as one request with a fixed 120 s limit (`HTTP_TIMEOUT`), and one
    failed chunk drops the whole summary (`summarize_with_ollama`, `?` in the loop). The
    forwarder gave up at 115 s. The error was "HTTP 502: timeout: global".
  - One chunk, `qwen3.5:4b`, `num_ctx` 16384, idle Mac: 6000 characters 67 s, 16000
    characters 71 s. About 55 s of that is writing about 700 tokens at 12 tokens per
    second. So a smaller chunk does not help; it only makes more chunks. A meeting of 75
    minutes has about 6.
  - Margin Desk starts at the same moment (the `post_record` hook) and asks the same
    Ollama model, with `num_ctx` 12288 where Margin asked 16384. Ollama runs one request
    at a time (`OLLAMA_NUM_PARALLEL` 1) and loaded the model again at each change of
    context: 14 loads on 19 Dec, about 18 s each, and a summary chunk waited behind each
    Desk request. Ollama's log shows chunks at 1m29s to 1m55s and 500 at 1m55s.
- Pick:
  - **Time and retry** (UPSTREAM-PATCHES #66): one Ollama request may take 600 s, and a
    chunk is asked for up to 3 times. The forwarder follows the limit.
  - **A queue** (`summary_queue.rs`): at launch and every 2 minutes, the newest meeting
    whose first summary failed (`note_failure`), and that is `transcript-only` or `degraded`, has none of the five sections that a
    summary replaces (Summary, Decisions, Action Items, Open Questions, Commitments, which
    a person may have written) and has a transcript
    gets the same call as the Summarize button, one at a time. It waits while a recording, a
    transcription or a summary runs, and while Ollama does not answer with the model. A
    failure counts: the second try is 10 minutes later, the third an hour later, then the
    Summarize button is left. The tries are in `state/summary-queue.json`. A failed
    automatic summary after a meeting is the first try. The queue also names an untitled
    meeting from its summary (D92, only the frontmatter title changes, never the file name, so
    links and Desk keep working).
  - **Changed on 27 December 2026, after a review.** The first version took every old meeting
    with no summary. That used the plan of the user without a question, so the queue now has
    only meetings that `note_failure` added. An entry from the first version has no
    `after_meeting` mark, and the queue does not try it. The old meetings, also the 34 above,
    wait for the Summarize button.
  - **What uses up no try:** a place with *No Claude*, which is a choice, a Claude account that
    is signed out or is another one (`wall::ready`), and a recording that starts. A recording
    stops the run of the queue at once (`claude_job::stop_for_recording`). It does not stop a
    Summarize click or the first summary of a meeting, because the user waits for those.
  - Desk's `numCtx` in `~/.margin-desk/config.json` is 16384 now, so the two stop
    unloading each other. Not a code change; the old file is `config.json.bak-2026-12-19`.
- Cost: when a recording starts while the queue asks for the title, the meeting keeps its old
  title. The 34 meetings are about 258000 words. With the Summarize button
  they are about 110 chunks (a 16000 character chunk is about 2300 spoken words) at 70 s, two
  hours of the model. With the knowledge wiki on
  (it is off here), a meeting whose first try failed was already put in the wiki without a
  summary (D70), and a queue success adds one more log line for it.
- UNKNOWN: whether Margin Desk waiting on the model still pushes a chunk past 600 s. It
  would take a Desk call of more than 9 minutes. Not measured with a live meeting.
- Test: `summary_queue::tests`, `summarize::tests::an_ollama_chunk_that_fails_once_is_asked_again`,
  `claude_job::tests::a_recording_stops_only_the_runs_that_give_way`, and three tests of the
  queue's loop with a stand-in `claude` in `tests/wall.rs`. No real summary was run here.

### D219. Screenshots of a call are on by default, and Google Meet in Chrome counts
**Replaced by D222 on 27 December 2026.** Only "call recordings only" stays.

- Report (owner, 19 Dec 2026): "the screenshots should be taken automatically, look at the
  Granola feature where it takes screenshots automatically".
- EVIDENCE, Granola's own record of one call (25 Nov, 79 minutes, someone sharing ERPNext):
  16 screenshots in about 6.5 minutes, 10 to 60 seconds apart, only while a screen was
  shared. Each has a time (minutes and seconds after the first) and a machine-written
  description of the visible text. Nothing is clicked.
- What Margin already had (D207, D208): the helper, the change test (10 of 64 hash bits,
  20 s apart) and the `## Screens` section with the text. What kept it from behaving like
  Granola's:
  1. It was off by default and macOS was asked only when the user found the setting.
  2. It looked only at the apps in `call_detection.apps`. This Mac's list is Zoom, Teams
     and Webex, so a Google Meet call in Chrome, the common call here, never matched.
  3. It ran in in-person recordings too, where no screen is shared.
- Pick:
  - On by default, stored inverted (`no_screen_auto_capture`, a missing key is on, like
    the recording chip), so an existing prefs file gets it. Turning it off in Settings
    works as before.
  - Call recordings only.
  - The windows it may snap are the call apps and `BROWSER_APPS` (Chrome, Safari, Arc, Edge,
    Brave, Firefox, "Google Meet" app windows). The change test stays, so a browser the
    owner reads alone during a call keeps a snapshot only when its content changes.
  - The first call recording asks macOS for Screen Recording once (`screen_access_asked`).
    This reverses D208's "never at Start". macOS applies a new grant at the next launch, so
    the first call may have no snapshots, and Margin says so in the toast.
- Cost: Margin cannot tell a shared tab from a private one, and Granola can. With Chrome in
  the list, a snapshot may hold a browser window that was not shared. It stays on this Mac
  and in the meeting's folder on Drive, and Settings turns it off. A shared-screen signal
  (the call app's "you are sharing" window) would narrow this; it was not built because it
  cannot be tried without a live share.
- UNKNOWN: the capture itself. D207's OCR and capture were never run on a real call, and
  this change did not run them either (a test would snap this Mac's real screen). It needs
  one call with a screen shared, Screen Recording allowed and Margin reopened.
- Test: `screens::tests::auto_capture_looks_at_the_call_apps_and_the_browsers_once_each`,
  `access_is_asked_once_at_a_call_recording_unless_auto_capture_is_off`.

## D220 - A meeting has at most 10 speakers, and fewer when the calendar says so
**Replaced by D223 on 27 December 2026.** The limit is gone.

- Found in the log: clustering split three real meetings into 15, 28 and 35 speakers.
- `corecfg` sets `diarization.max_speakers` to 10 when the config has none, so a hand-edited
  limit stays, and turns on `max_speakers_from_attendees` (the smaller of that and the cap
  wins when the matched event lists attendees). Both diarizers honour it: they merge the
  closest clusters until the cap is met.
- Cost: a meeting of more than 10 people has some voices merged. Raise it in `config.yaml`
  (`diarization.max_speakers`).
- Not changed: live-transcript drops (324 warnings) lose lines only in the live view, because
  the final transcript is built from the recording; they come from the live model keeping up
  with the call. Silent or empty stems (14 recordings) are already reported to the person by
  `capturenotice`; they come from the audio setup (a Bluetooth headset, system audio).

## D221 - Margin's own work moves onto next-release 0.0.16

- **What:** the branch merges upstream `next-release`. The vendored core is now the minutes
  fork at `d5d083e` with Margin's core patches on it. Margin's decisions D103 to D120 are
  now D203 to D220, and core patches #25 to #40 are now #52 to #67, because upstream uses
  the old numbers.
- **Upstream replaces:** the core microphone watchdog (#64 and the D209 restart), the
  calendar offer that closed after five minutes (upstream's offer ends with its meeting),
  and the library's title tidy (upstream's `titles::shown`).
- **Why a merge:** 80 commits of ours against 334 of theirs. A merge keeps every commit of
  both sides, so nothing can drop out unseen.
- **Wiki and folders:** once folders are in use, the knowledge wiki is off, in the worker
  (upstream, D107) and in the app's own update after a summary.

## D222 - Pictures of the screen stay on this Mac, and only a click starts them

New fact: a review of D219 found that a picture could show a private browser window, that the
text of the screen went into the meeting file, and that macOS asked for Screen Recording at the
start of a recording. The meeting file can sync, and Ask and the MCP server read it.

- **Default.** Automatic pictures are off when the setting is missing. A saved
  `no_screen_auto_capture: false` stays on, because it can be a choice. Each save on a test build
  wrote that value, so those users stay on.
- **Permission.** Only Snap and the switch in Settings ask for Screen Recording. The bridge of
  the end-to-end pass refuses both, so no prompt can come there.
- **Which window.** Options: (a) the call apps and browsers of D219, (b) a browser window with
  the title of a call, (c) only a window that the app name and the title prove. Pick: (c). A
  browser does not say that a window is private, and its tab can change. Zoom counts with the
  title of its meeting window, and Google Meet counts as an installed app. Teams and Webex do
  not count, because a chat can have the same title as a meeting. With no such window, nothing
  is captured. The helper looks again after the capture and drops the picture if the window is
  no longer the call.
- **Where.** Options: (a) beside the meeting file, (b) a switch to share them, (c) the local
  audio folder of D213. Pick: (c), with no switch. The pictures and `screens.md` are in
  `audio/screens/<job>`. The meeting file has only `local_screens: "<job>"`. The meeting shows
  them. *Copy*, Ask, the MCP server, search and the summary do not have them. The name can hold
  only letters, digits, `-` and `_`, so a synced file cannot lead Margin to another folder.
  They go with the meeting to the Trash, and with its audio when *Keep audio* removes it.
- **Old files.** A test build wrote `## Screens` into the file. The MCP server and *Copy* leave
  that section out, and so does the meeting that Ask puts in its prompt. Margin does not
  change the file, so Claude can still find the section when Ask opens files by itself, for
  example for a question about a folder.
- **Moves.** `moves.rs` reserved each new name with a file, and a folder cannot replace a file.
  It now reserves a folder with a folder.
- **Trash (adds to D122).** The entry in `summary-queue.json` and the facts of the meeting in
  `knowledge-review.json` go. The names that the user merged stay, because a merge belongs to a
  person and not to a meeting.
- **Review (changes D214).** Review, Accept and *Merge* ask `wiki_open` first. A merge reads all
  meetings of a person, so with folders it could mix them and *Hidden*.
- **The Ollama forwarder (D69, D210).** Any program or web page could use its port. Its address
  now has a random secret that is new for each call. It takes only POST to `/api/generate` and
  `/api/chat`, and only with its own `Host`.
- **Windows.** There is no helper, so the Snap buttons and the switch do not show.
- Cost: a call in a browser, Teams or Webex gets no automatic pictures. Snap works there.
- Not measured: a real capture of a call, and the titles of the windows of Zoom and Google Meet.

## D223 - No limit on the number of speakers

New fact: a review of D220 and issue #81. An invitation with two people can have five who
speak, and a meeting can have more than ten. At a limit, core merges the closest voices until
the number fits, also two voices that speak in the same window. So two real people get one
label.

- **Options:** (a) the limit of D220, (b) a higher limit, (c) no limit. Pick: (c). Each limit
  merges real people when it applies.
- **What still holds back wrong labels:** core merges two voices only when they are similar
  enough (`diarization.threshold`). In core's path that groups the whole recording at once
  (`diarize_tracks.rs`), it also never merges two voices of the same window. Core
  also has a ceiling of 64 voices. *Standard* counts it before similar voices are merged. Above
  it the grouping ends with an error, as it did with the limit of D220, and nobody is merged.
- **Config files.** The test builds wrote `max_speakers` 10 and `max_speakers_from_attendees`
  true into the file. Margin removes the 10 and turns the other off. Another number is a hand
  edit and stays. A 10 that a person wrote looks the same as ours, so it goes too.
- Cost: a meeting can again get 15 to 35 labels, as the three in D220 did. D106 hides much of it
  in the view. Issue #81 has the next step: count again with core 0.46, then mark very small
  voices as unknown.
- Test: `corecfg::tests::no_limit_on_speakers_puts_real_people_on_one_label`.

## D224 - The command after each meeting runs when the meeting file is complete
**Changed by D229 on 28 December 2026:** a Quit during the first summary does not separate the
command from the summary, and the first folder waits for one command only.

New fact: a review of 0.0.16. Core ran `hooks.post_record` in the worker, right after the
transcript. The last typed notes, the clean-up and the summary were not in the file yet. D203
listed this as a known gap.

- **Options:** (a) leave it, (b) move the clean-up into the worker, (c) Margin runs the command.
  Pick: (c). Only Margin knows when the first summary is written.
- **When.** Once for each new meeting: after the first summary, or at once when no summary will
  come (no summary engine, no speech, *No Claude*). After a failed summary it waits for the last
  try of the queue (D218), and never more than 24 hours. *Summarize again* does not run it.
- **How.** The worker never gets the command. `aftermeeting.rs` starts it in a process of its own,
  so it goes on when Margin closes. What is owed is on disk, in the list of the summary queue.
- **Folders.** With folders or hidden meetings it does not run, as before (D107). Settings →
  Knowledge now says so, also for the wiki.
- Cost: a summary that fails can delay the command by more than an hour. `margin --dev process`
  does not run the command.
- Test: `summary_queue::tests::the_command_after_a_meeting_waits_for_the_last_try_and_is_given_out_once`
  and three tests in `tests/wall.rs` whose names start with `the_command_after_a_meeting`.

## D225 - Ollama gets a window that fits the part, and less memory for less time

New fact: the same review. A window of 16384 for 30 minutes takes memory that a recording needs,
and three tries of a part that times out keep the computer busy for half an hour.

- **Window.** 8192 tokens fit a part in English. They do not fit a part in Hindi: core cuts at
  16,000 bytes, which is about 5,300 Devanagari characters, and a small model can need two tokens
  for each. A window that is too small cuts the text without an error (D217). Options: (a) always
  16384, (b) smaller parts, (c) a window from the size of the request. Pick: (c), from 8192 up, in
  steps of 2048, with 1024 tokens for the answer and 4096 more when the model thinks first (not
  measured). A full part in Hindi gets about 14,336.
- **Fewer loads.** Ollama loads the model again when the window changes. So the window does not get
  smaller during one summary, and a larger window that is already in memory stays.
- **Modelfile.** A larger `num_ctx` in the Modelfile of the user wins (`/api/show`).
- **Memory.** `keep_alive` is 10 minutes. A recording that starts sends `keep_alive: 0`, but not
  while Margin still uses the model.
- **Tries.** One more try, only after a lost connection or a 5xx. The forwarder answers 504 for its
  own timeout, and core does not ask again.
- Not measured: tokens for each Devanagari character, and the memory on a real Ollama.
- Test: `ollama_proxy::tests::a_full_part_fits_in_english_and_in_hindi` and the tests beside it,
  `summarize::tests::a_timeout_or_a_refusal_is_not_asked_again`.

## D226 - The clean-up keeps what a person can say, and each line can go back

**Changed by D230 on 28 December 2026:** a title line goes only beside a line with the prompt's
fixed words, and "(laughs)" and a line in another script stay.

New fact: the same review. "Can you hear me?" from two people at the start of a meeting with no
title went, because the title came from those words. "Thank you for listening." went at the end of
a real talk.

- **Title echoes.** Whisper reads back only a title that it got. A meeting with no title at Stop
  has none, so its title is not used. A line equal to the title goes only when one speaker label
  has all of them.
- **Phrases.** "Thank you for listening" and the phrases about subscribing are things that
  people say. A line of these alone goes only when nothing else real is in the transcript.
- **Put back.** The meeting says how many lines went. *Show* lists them from the hidden
  `.scrubbed.txt` file, and *Put back* writes one into the transcript at its time.
- Cost: more made-up lines stay at the end of a recording. A line that goes back has the speaker
  label that it had, also after a rename. The clean-up can still take a "(laughs)" line and one
  short line in another script.
- Test: `scrub::tests::the_first_words_of_an_untitled_meeting_are_not_an_echo`,
  `a_removed_line_goes_back_to_its_time_once`, and
  `a_line_that_the_clean_up_took_can_go_back` in `tests/wall.rs`.

## D227 - A conflict copy has the date and the recording of its original

New fact: the same review. The name alone made "Standup (1).md" a copy of "Standup.md", also when
they were two meetings. *Keep* then moved a real meeting to the Trash.

- **Pick:** both files must have the same `date`. When the date has no time, both must have the same
  `duration` too. A different duration or a different `local_audio` means two meetings. A file with
  no date is not a copy.
- *Keep* now uses the Trash code of the rest of the app (`trashcan.rs`).
- Cost: a copy whose date the user edited is not marked.
- Test: `conflicts::tests::two_meetings_with_one_name_are_not_copies`.

## D228 - Margin shows the real mute, and reminds you of a hold

New fact: the same review. Core mutes while `~/.minutes/mic_mute` exists. Another Minutes program
can remove or make that file, and Margin showed its own copy of the state. A forgotten hold recorded
nothing, and nothing said so.

- **Mute.** The chip, the live view and the menu bar read the file. When the mute ends by itself,
  Margin says that the microphone is on again. When Margin cannot change the file, the button gives
  an error and does not change.
- **Hold.** A notification every 10 minutes. A hold does not end by itself, because it is there for
  private talk.
- Test: `recorder::tests::a_forgotten_hold_is_told_every_ten_minutes`, and
  `a_mute_that_ends_by_itself_is_shown` in `tests/wall.rs`.

## D229 - What a quit, a delete or the first folder can meet halfway

New fact: a second review of 0.0.16. It looked at what is left when Margin quits, when a meeting
goes to the Trash, or when the wall of D107 starts while other work runs.

- **First summary.** A new meeting goes into the queue of D218 just before its first summary, with
  no try used up. It leaves the queue when the summary is written, or when none is wanted. After a
  Quit, the next start writes the summary, and the command of D224 waits for it. An old meeting
  still never gets into the queue. So the lower limit of 150 words in D218 is gone. It was there to
  leave short old recordings alone, and it left out a short new meeting after a Quit.
- **A delete during a summary.** The summary holds the lock of the file for as long as the model
  writes. A delete stops it first, as a move does (D107), and puts the notes that you typed in the
  meanwhile into the file. Then the file goes to the Trash. The stopped summary shows no error.
- **The command and the first folder.** Options: (a) stop the command of the user, (b) wait for all
  commands, (c) wait for the one that runs. Pick: (c). To stop a program of the user halfway can
  leave its work half done. The first folder and the first Hide wait at most 15 seconds, and then
  say that the command still runs. No other command starts while they wait. Each meeting leaves the
  list on disk just before its command starts, so a crash loses at most one command.
- **The wiki and the first folder.** A merge, a decision in Review and an update hold the same lock
  as a summary. So the wall starts before them or after them, and never in the middle.
- **Pictures.** The name of the folder goes into the meeting file before the first picture goes into
  the folder. So a delete finds all pictures of a meeting, also after a crash. A delete also takes
  the ones that still wait in the drafts folder. The list of the pictures is on disk from the first
  picture, and before Margin queues the recording. Options for a recording that made no meeting:
  (a) delete its pictures at the next start, (b) keep them. Pick: (b), because a start cannot know
  that no meeting comes: the audio can wait in `failed-captures`. The list then has the name of
  that audio, and a meeting that you make from it on the start page gets the pictures. Margin
  deletes pictures only with a recording that is too short to save, also on each side of a call,
  with a delete of the meeting,
  with *Keep audio* and with a Reset. Cost: when you never make that meeting, its pictures stay in
  the drafts folder until a Reset.
- **The question about typed notes.** After a reload of the page, the draft of D211 showed as if it
  was saved. Now `read_meeting` says that a draft waits, and the meeting asks again at once.
- **Edited meetings and the wiki.** Core's update of the wiki takes out the facts of each meeting
  whose file changed, and read only one of them again. Options: (a) Margin updates the wiki after
  each edit, (b) core reads all changed meetings again. Pick: (b) (UPSTREAM-PATCHES #68), because
  (a) does not see an edit that another app made while Margin was closed. A meeting that was never
  in the wiki still stays out. A meeting that cannot be read at that moment is read at a later
  update. A restricted or a deleted one is not.
- **Size of an Ollama model.** Ollama tells the size only after a download starts. Options: (a) ask
  the registry of Ollama on the internet, (b) keep the size of the model that Margin starts with.
  Pick: (b), because (a) is a new connection that tells Ollama which model you look at. Changed by
  D230: a small table has the size of each model that Margin names.
- **Audio on its way.** A delete waits for the move of D213 that runs. After a cut-off move, the
  audio goes back beside the meeting first, and then to the Trash with it. A meeting that is not at
  its old place is looked for in all of the meetings folder. When a file there cannot be read, the
  audio waits for the next start. When the meeting is at its old place and has no link, the audio
  goes back, whatever the other files say.
- **Conflict copies.** The kept file gets the links to the audio and the pictures that only the
  other file has.
- **Typed notes.** A draft goes only with a delete in Margin. Options for a meeting that is not
  there: (a) drop the draft, (b) keep it. Pick: (b), because the disk of the folder can come back.
  Cost: the draft of a meeting that was deleted or renamed in another program stays in Margin's
  folder.
- **Windows.** The first test builds of 0.0.16 kept the audio in `%LOCALAPPDATA%\Margin\audio`.
  Options: (a) move it and write the links again, (b) read both places. Pick: (b), because (a)
  changes synced files. Cost: an uninstall deletes the audio in the old place.
- **Old pictures.** When a move gives a meeting another name, the links of the first builds to
  `<meeting>.screens` get it too.
- Test: `a_quit_during_the_first_summary_loses_neither_the_summary_nor_the_command` and
  `the_first_folder_waits_for_one_command_and_says_so` in `tests/wall.rs`, and
  `claude_job::tests::the_wall_waits_for_a_change_to_the_wiki`. For the files:
  `pictures_reach_their_meeting_later_or_go`,
  `the_pictures_of_a_recording_that_was_not_queued_wait_for_its_meeting`,
  `the_holds_and_the_audio_of_a_recording_that_failed_stay_together` and
  `a_delete_stops_the_summary_and_takes_the_typed_notes_to_the_trash` in `tests/wall.rs`,
  `capturelog::tests::the_log_of_a_recording_with_no_hand_over_goes_to_its_job_or_its_audio`,
  `a_delete_takes_audio_and_pictures_that_were_on_their_way`,
  `typed_notes_stay_when_the_meetings_folder_is_not_there`,
  `typed_notes_wait_in_a_draft_while_the_view_asks`,
  `an_edited_meeting_keeps_its_facts_in_the_wiki` in `tests/wall.rs`,
  `localaudio::tests::a_cut_off_move_finds_a_meeting_that_went_to_another_folder`,
  `localaudio::tests::a_file_that_cannot_be_read_does_not_keep_the_audio_from_its_meeting` and
  `conflicts::tests::the_kept_file_gets_the_links_that_only_the_other_one_has`.

## D230 - The clean-up needs strong evidence, and a size only for the models Margin names

New fact: a run of pull request 66 on a Mac. The clean-up took real speech: every line of a call of
"Yes.", "No." and "Okay.", one short Russian or Arabic line in an English meeting, and "(laughs)".
A review of the rules found three more: a title said twice by people under one speaker label, talk
about subtitles, and a half sentence beside a real answer.

- **Options:** (a) keep the rules, because *Put back* returns a line, (b) remove a line only when its
  own words show that Whisper made it up, or when the recording has no real line. Pick: (b). The
  summary does not see a line that is gone, and nobody looks for it.
- **Answers.** "Yes", "no", "okay" and "yeah" are speech, also alone. A lone "Thank you." or "Bye."
  still goes. When two speaker labels say different ones, that is a conversation, and it stays.
- **Another script.** The language of a line is no evidence. The rule for one stray line is gone.
  The known phrases in Russian, Arabic and other languages still go.
- **Brackets.** Marks for silence, music and noise always go. Any other line of at most four words in
  brackets, such as "(laughs)", "(wind blowing)" or "[inaudible]", goes only when no real line is left.
  So a silent recording gets no title and no summary from it. More words in brackets are a sentence.
- **Title.** Title-only lines go only when the same speaker label also has a line with the fixed words
  of the prompt.
- **Subtitles.** A credit must start the line, and a start that a person can say needs its known
  second part, such as "Amara.org". "Sous-titres" and "suscríbete" alone go only when nothing real
  is left.
- **Half sentences.** A line that starts with "..." goes only when a made-up phrase was removed and no
  real line is left. This can still take real words from a very short recording. *Put back* returns
  them.
- **One bad job.** An error in the program while Margin finishes one meeting does not stop the other
  meetings. Margin tries that meeting again at the next start: its marks for a new and an
  untitled meeting go only after the clean-up.
- **Audio with no meeting.** The start page offers the mix, because it has both sides, and a side of
  the call when that has more than twice as much sound. A long silent microphone does not count. A
  Reset that deletes the meetings also moves the pictures and the typed notes that an earlier Reset
  kept in `failed-captures` to the Trash. It knows them by the names that Margin makes, so another
  note or folder there stays.
- **Ollama errors.** Core gives only `provider_error` for a failed summary. So the forwarder keeps
  the last failure, and Margin puts it in the place of `provider_error`. Only a 504 of the
  forwarder is about the time limit. Another HTTP error is not, whatever its text says.
- **Download size.** The table has llama3.2, gemma3 and qwen3, from the manifests of the Ollama
  registry on 28 December 2026: 2.0, 3.4 and 5.2 GB. For another model Settings shows no size. The
  app asks nothing. Cost: a new version of `latest` can make a size old.
- Cost: more made-up lines stay, for example "Okay." on a silent recording, or a new Russian credit
  that is not in the list.
- Test: `a_call_of_short_answers_keeps_every_line`,
  `speech_in_another_language_is_never_scrubbed`, `the_title_said_by_two_people_stays`,
  `a_sound_that_people_make_stays_and_a_mark_for_silence_goes`,
  `a_phrase_that_a_person_can_say_stays_after_real_talk`, `talk_about_subtitles_is_not_a_credit` and
  `a_half_sentence_goes_only_beside_a_made_up_line_and_no_real_one` in `scrub.rs`,
  `only_a_timeout_of_ollama_talks_about_the_time_limit` in `summaries.rs`,
  `the_message_says_if_ollama_was_too_slow_or_had_an_error` in `tests/wall.rs`,
  `a_new_meeting_leaves_the_facts_of_an_edited_one_in_the_wiki` in `tests/wall.rs` for the wiki part
  of D229, `lines_without_a_speaker_are_read_too` in `scrub.rs`,
  `a_sentence_in_brackets_is_speech` in `scrub.rs`,
  `a_job_that_panics_is_not_finished_and_the_thread_goes_on` and
  `a_panic_in_the_clean_up_leaves_it_for_the_next_start` in `processing.rs`,
  `a_reset_knows_what_an_earlier_one_kept_from_a_note_of_the_user` in `reset.rs`,
  `a_side_of_a_call_is_offered_when_the_mix_stopped_early` in `recorder.rs`,
  `a_reset_leaves_what_it_must_and_nothing_else` in `tests/seams.rs`, and `settingsHelp.test.ts`.
