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
- Off on Windows, and hidden in the UI:
  - Record call. Core's call capture is for macOS only. Upstream tracks capture with
    WASAPI loopback in silverstein/minutes issue 253. Margin offered to contribute it
    there on 2026-11-17.
  - The recording chip. It needs a window above full-screen apps on every desktop.
    Start does not hide the window on Windows.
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

### D80. A vendored minutes-core with patches, at v0.34.2
- From pull request 25, where the copy was at `209265f`. Differs: the copy is v0.34.2, the
  pin of 0.0.13, and #34 is rebuilt for v0.34's decode plan.
- New fact: the next transcription and speaker gains need changes inside core: VAD and
  decoding settings, the vocabulary prompt, the speaker count, short speaker tracks, RTTM
  output, the speaker pipeline, model fallbacks, and the meeting chunker. Core has no
  settings for any of them (UPSTREAM-PATCHES.md #25–#35). The owner chose to vendor again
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
  - None of the 11 patches is in v0.34.2. #25 to #30, #32 and #35 applied without changes.
  - #31: v0.34.2 builds every summary prompt in `build_system_prompt_for_config`, so the
    switch goes through that function. The old branch first added the rule for everyone.
    Here the switch comes with the rule.
  - #33: the per-chunk whisper loop is gone. `MeetingGroupDecoder` loads the model once per
    meeting, keeps the fallback's config and puts the fallback record on its lines. The
    record joins v0.34.2's list of processing warnings. A meeting built only from accepted
    rolling spans has no record (UPSTREAM-PATCHES.md #33, "Gap").
  - #34: rebuilt. The chunker now feeds `DecodePlan`, so `MeetingChunking` goes into every
    plan: the whole-file pass, checkpoint spans, the recording-time cutter and Margin's
    `piece_cut`. A cut after a padded chunk is the pad closer to the chunk's end. A rolling
    piece after a pause shorter than 0.8 s plus the pad does not match, and core decodes it
    again after Stop.
  - The old branch's two review-fix commits stay separate commits. Their summary part is
    in #31.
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
  runs after it. The vendored core's prompt rule (UPSTREAM-PATCHES #31,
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

## The rest of pull request 25 (0.0.13)

Each decision in this section comes from pull request #25 (author Sumanth Udupi), ported by
hand onto 0.0.13 with the vendored core of D80. The first line says what differs from the
pull request, which also drew on its last unmerged session (`wip/ship-session-2026-11-28`).

### D69. Ollama summaries ask the model not to think first, through a local forwarder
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
- Margin sets only `diarization.model`. The speaker patches of the vendored core (D80, #27 to
  #30) stay at upstream's defaults.
- Not measured on v0.34.2.

### D70. Settings → Knowledge: the wiki with no model, and a command after each meeting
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
  - Owner's pick (1 Dec 2026, #36), over the first rule of this entry, which allowed up to 3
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

### D103. Known gap: the command after each meeting sees the transcript before Margin cleans it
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
  where #33 was adapted to its decode plan (D80).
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
    #33). Margin sets `missing_model_fallbacks` only while Hinglish is selected. A missing
    file never blocks the other downloads.
  - While it is selected, the transcription language is `hi`. `save` remembers the language
    from before (`language-before-hinglish` next to config.toml), and gives it back when
    another model is chosen.
  - Rolling transcription is off with it (`corecfg::rolling_supported`). Rolling pieces must
    come from the final pass's model, and this one cannot keep up live.
  - The live transcript uses Balanced (`small`), as with Best.
- The model is not on the speech model buttons in Settings or setup, as in the pull
  request. Settings and setup add it with a file chooser beside them (D104).
- Not measured on v0.34.2.

### D83. Hinglish: which language each model runs with, and what the notices say
- From pull request 25. Differs: none in the rule.
- New fact (review of D81, 27 Nov 2026): core read `transcription.language` (`hi`) where the
  Hinglish model never runs: the live transcript, which uses `small`, and the process trace
  of a meeting that fell back. Core skips a fallback that fails to load, and a broken file of
  500 MB or more passes Margin's size check.
- Rule in core (UPSTREAM-PATCHES #33): while `missing_model_fallbacks` is set, `language`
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
- Gap (UPSTREAM-PATCHES #33): a meeting built only from accepted rolling spans has no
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
    0 also drops the vocabulary and the name and title hints (UPSTREAM-PATCHES #25). The
    pull request saved its 0 into config.toml, so a 0 counts as Margin's value and follows
    the setting. Any other number is the user's.
  - `piece_cut::chunking` is `MeetingChunking::from_config` of the job's config, so rolling
    pieces are cut with the chunking that the final pass uses.
- New fact (synthetic speech in the piece_cut tests, 1 Dec 2026): with a 300 ms pad, every
  piece still ends at a cut of the whole stem's padded plan, but core accepted only 2 of 7
  pieces. With core's defaults it accepts all of them. Before padding goes on, the span
  check of UPSTREAM-PATCHES #34 must be measured on real recordings, or rolling work is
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
  (the span check of UPSTREAM-PATCHES #34) was not run, and the 1 Dec synthetic test above
  lost 5 of 7 rolling pieces with a 300 ms pad. c25p300 is the candidate. It goes in when
  that check passes on real recordings. Conditioning needs its own runs on a build where
  the setting applies.
- To do: run the live rolling check with c25p300 and set the pair from it. Measure
  conditioning on a build with `NO_TEXT_CONTEXT = true`, set the switch from the result, and
  add the line under *Names and words to spell right* that the word list turns conditioning
  back on.

### D104. The Hindi + English model gets a file chooser in Settings and setup
- New fact (owner, 1 Dec 2026, #35): with D81 the model worked only from a file copied by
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

### D105. Hold skips the held time: the recording and its times leave out the gap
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
  - Core (UPSTREAM-PATCHES #36): `set_capture_held(true)` makes the writer drop the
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

### D106. Mute the microphone of a call, without the silent-microphone warning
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
  - The core watchdog of D109 counts digital zeros before the mute fill, so a mute never
    restarts the mic.
  - Shown clearly: a struck mic on the chip face and a pressed Mute button, a red Unmute
    in the toolbar, *Unmute* in the menu bar.
- Test: `capturewatch::tests::a_muted_microphone_never_warns`.

### D107. Screen snapshots: a Swift helper with ScreenCaptureKit and Vision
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

### D108. Screen Recording is asked for only when needed, and auto-capture is off by default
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

### D109. B7: a Bluetooth headset left the mic stem silent for a whole call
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
  - Core (UPSTREAM-PATCHES #37): a voice watchdog in the dual loop restarts the capture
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

### D110. One resident Ollama brain model, kept in memory by the forwarder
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

### D111. Margin reloads when another app changes a meeting file
- New fact: the meetings folder is often a Google Drive or iCloud folder, and Obsidian and
  the minutes CLI write the same files. Margin read a file again only at window focus, so
  a change from a sync showed late, or never while the window kept focus.
- Options: poll every few seconds, or watch the folder. Margin already has `notify` 8.2.2
  in the lock, through minutes-core, so watching adds no new code to the build.
- Pick: **watch the folder** (`fswatch.rs`), recursively, and report a meeting file (a
  visible `.md` file at the depth the library reads) once it has been quiet for 600 ms, or
  after 3 s for a file that never goes quiet. The page gets `meetings-changed` with the
  changed and removed paths. The library reads again. The open meeting reads again, or,
  with unsaved notes, shows *Changed on disk. Reload?* and holds the autosave until you
  answer: *Reload* drops the unsaved notes, *Keep mine* saves them over the file's notes
  section. During processing or a summary the view leaves the change to those, which
  reload it themselves. A removed open meeting closes.
- Margin's own saves: `fsutil::write_atomic` records a hash of each file it writes, and a
  summary records the file that core wrote. A change whose file still has that hash is
  dropped. A hash, not a time window, so a sync client that rewrites the file a second
  after Margin's save still reaches the page. Temp files are hidden names and never count.
- The watcher checks every 5 seconds that it watches the folder in the settings, and moves
  when the folder changes.
- `notify` goes into Margin's Cargo.toml at "8.2", the release minutes-core already locks.
- Not measured: how a large Drive folder behaves with FSEvents. The library list cache
  (by size and time) keeps the reread cheap.

### D112. Sync conflict copies: a badge, a compare, and keep one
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

### D113. Audio can stay on this Mac while transcripts go to Drive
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
    move to `<Margin>/audio/<same relative path>`, and the meeting's frontmatter gets
    `local_audio: "<path>"` as its last key, under the file lock. The other keys keep
    their bytes, and a summary keeps the key (D24, unknown keys). A move across volumes
    copies, keeps the change time, checks the length and then removes the source.
  - The meeting plays the moved file, and Move to Trash takes it with the meeting. A
    `local_audio` path outside Margin's audio folder is ignored, so a synced file cannot
    make Margin play or delete anything else.
  - *Keep audio* applies to the moved files with the same switch and days as core's
    cleanup (`auto_cleanup`, `successful_audio_days`), by each file's change time. A
    meeting with `audio_retention: pinned` keeps its audio, as in core.
  - The voice embeddings sidecar stays beside the meeting: *Remember this voice* reads it
    there, and it is a few KB.
- Not done: meetings recorded before the switch was turned on keep their audio where it
  is. Reprocessing a meeting from its moved audio is not tested. Another computer that
  syncs the folder sees the `local_audio` key and no audio, and plays nothing.

### D114. Settings → Knowledge → Review: Accept, Edit or Reject, and merges on a click
- New fact: core counts the facts below `min_confidence` ("strong") and drops them, for
  example "Mentioned in meeting" for a person who was discussed. Its name clustering
  (`entity_cluster`) finds likely duplicates but is private, and core has no merge.
- Options: keep a review list in Margin and write the wiki itself (a second writer beside
  core's provenance manifest, which would retract Margin's lines as unowned), or a core
  patch that keeps the list and applies decisions inside core's own authorized write.
- Pick: **the core patch** (UPSTREAM-PATCHES #38). Margin sets `knowledge.review` with the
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

### D115. Search by meaning: core's embed worker as a helper, off until you turn it on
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
    is ready and after another app changes a meeting file (D111). Core keeps one helper
    process warm for all searches. The index and the model stay on this computer.
- Tested: core's two real-worker tests pass with the helper built here and the downloaded
  model (`real_worker_ranks_the_meant_document_first`,
  `real_sync_and_search_follow_content_and_sensitivity`). Margin's own path from the
  switch to a fused result is tested with a fake meaning list, not with the real helper.
- No new dependency in Margin's Cargo.lock: `semantic` and `semantic_search` are already in
  the vendored core.

### D116. Hybrid search: word hits and meaning hits by reciprocal rank fusion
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

### D117. A 27-minute meeting on resident Ollama: the summary ran, but its context is 4096 tokens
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

### D118. A summary is tried again, in the background, until it is written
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
  - **Time and retry** (UPSTREAM-PATCHES #39): one Ollama request may take 600 s, and a
    chunk is asked for up to 3 times. The forwarder follows the limit.
  - **A queue** (`summary_queue.rs`): at launch and every 2 minutes, the newest meeting
    that is `transcript-only` or `degraded`, has no `## Summary` and has at least 150 words
    gets the same call as the Summarize button, one at a time. It waits while a recording, a
    transcription or a summary runs, and while Ollama does not answer with the model. A
    failure counts: the second try is 10 minutes later, the third an hour later, then the
    Summarize button is left. The tries are in `state/summary-queue.json`. A failed
    automatic summary after a meeting is the first try. This writes the 34 meetings' summaries
    without a click, and also names an untitled one from its summary (D92, only the
    frontmatter title changes, never the file name, so links and Desk keep working).
  - Desk's `numCtx` in `~/.margin-desk/config.json` is 16384 now, so the two stop
    unloading each other. Not a code change; the old file is `config.json.bak-2026-12-19`.
- Cost: the 34 meetings are about 258000 words, so about 110 chunks (a 16000 character chunk is
  about 2300 spoken words) at 70 s, two hours of the model, one meeting at a time, only while Margin is idle. With the knowledge wiki on
  (it is off here), a meeting whose first try failed was already put in the wiki without a
  summary (D70), and a queue success adds one more log line for it.
- UNKNOWN: whether Margin Desk waiting on the model still pushes a chunk past 600 s. It
  would take a Desk call of more than 9 minutes. Not measured with a live meeting.
- Test: `summary_queue::tests`, `summarize::tests::an_ollama_chunk_that_fails_once_is_asked_again`.
  The queue's loop and the real summaries were not run here (they would write to the
  meetings folder on Drive).

### D119. Screenshots of a call are on by default, and Google Meet in Chrome counts
- Report (owner, 19 Dec 2026): "the screenshots should be taken automatically, look at the
  Granola feature where it takes screenshots automatically".
- EVIDENCE, Granola's own record of one call (25 Nov, 79 minutes, someone sharing ERPNext):
  16 screenshots in about 6.5 minutes, 10 to 60 seconds apart, only while a screen was
  shared. Each has a time (minutes and seconds after the first) and a machine-written
  description of the visible text. Nothing is clicked.
- What Margin already had (D107, D108): the helper, the change test (10 of 64 hash bits,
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
    This reverses D108's "never at Start". macOS applies a new grant at the next launch, so
    the first call may have no snapshots, and Margin says so in the toast.
- Cost: Margin cannot tell a shared tab from a private one, and Granola can. With Chrome in
  the list, a snapshot may hold a browser window that was not shared. It stays on this Mac
  and in the meeting's folder on Drive, and Settings turns it off. A shared-screen signal
  (the call app's "you are sharing" window) would narrow this; it was not built because it
  cannot be tried without a live share.
- UNKNOWN: the capture itself. D107's OCR and capture were never run on a real call, and
  this change did not run them either (a test would snap this Mac's real screen). It needs
  one call with a screen shared, Screen Recording allowed and Margin reopened.
- Test: `screens::tests::auto_capture_looks_at_the_call_apps_and_the_browsers_once_each`,
  `access_is_asked_once_at_a_call_recording_unless_auto_capture_is_off`.

## D120 - A meeting has at most 10 speakers, and fewer when the calendar says so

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
- Test: `corecfg::tests::speakers_are_capped_unless_a_hand_edit_sets_another_limit`.
