# Architecture

This page says which process runs what, who owns which file, how each part updates, and
what happens to a meeting from Start to the finished file. It describes Margin 0.0.12 with
minutes-core v0.46.0. Decisions are linked by number ([DECISIONS.md](../DECISIONS.md)).

When a change moves work to another process, adds a file, or changes a step below, change
this page in the same commit.

Names: "Margin" is the app. "Core" is minutes-core, the upstream library that Margin
compiles in. A "job" is core's record of one recording that waits for or goes through
processing. A "piece" is one decode group that rolling transcription makes during the
meeting: about 30 s of speech, or less (D114). The first piece waits for about 2 minutes of audio.
The next ones are made as soon as they are complete (D145). A "plan" is what core knows about the
decode groups of a recording. "The
model" is the Whisper model that rolling transcription and the worker use. A "meeting file" is
the Markdown file in the meetings folder.

## 1. The processes

```
 Margin app process (Tauri)                      started by the user, or at login
 +-----------------------------------------------------------------------------+
 | main window    chip window    menu bar item    job watcher    updater       |
 | calendar watcher, calendar refresh, call detector, phone folder thread      |
 | recorder: capture thread (core), rolling thread, live transcript reader     |
 | core live transcript sidecar (a thread in core, Whisper)                    |
 +--+--------------+--------------------+--------------------+-----------------+
    |              |                    |                    |
    | one per      | at Stop, and       | each Ask, each     | on demand
    | audio source | at Retry           | summary            |
    v              v                    v                    v
 margin-speech   Processing worker    claude CLI           Ollama (HTTP,
 (Apple Speech)  (same binary,        (child process)      not a child)
                  --process-queue-worker,
                  own process group)
                  |
                  +-- core re-executes the binary for sandboxed worker roles
```

| Process | Who starts it | When it ends | Reads | Writes |
|---|---|---|---|---|
| **App** (`main.rs`) | The user, or the login item with `--at-login`. It starts in the menu bar then. | Quit. A Quit while recording saves the recording first. A Quit while a job runs asks first (D55, `tray::quit`). Closing the window only hides it. | Everything below. | `state/logs/margin.log` (also the worker's log), `prefs.json`, `config.toml`, `drafts/`, the meeting files, `state/chat/`. |
| **Window and chip** (`chip.rs` on macOS, `chip_win.rs` on Windows, `src/chip/`) | The app. The chip is a second webview (`chip.html`). | The chip hides when the main window is visible (D53). | Recorder events from the app. | Nothing on disk. |
| **Capture thread** (`recorder.rs`) | The app, at Start. It runs core's `record_to_wav_with_lifecycle`. | At Stop. | The microphone, and for a call the Core Audio process tap. | `state/current.wav`, and for a call `current.voice.wav` and `current.system.wav`, `state/recording.pid`. The ticker watches these files while it records (section 4). |
| **Core live transcript sidecar** | Core, inside the capture thread, as a thread. Off when Apple Speech is on. | At Stop. | The growing recording. | `state/live-transcript.jsonl`. |
| **Rolling thread** (`rolling.rs`) | The app, at Start. | At Stop (it finishes the piece that it is on, and Stop waits for that at most 20 s). It also ends early for a real failure (D95). | The growing stem files, `config.toml`, `vocabulary.toml`, the Silero model. | The model while the thread runs and no worker wants it, and pieces and plans in memory only. At Stop they go to core as a checkpoint (`state/jobs/<job>.checkpoint.json`). |
| **`margin-speech`** (`applespeech.rs`, `src-tauri/speech/`) | The app, at Start, one process for each audio source. Only when Settings → Recording → "Live transcript" is Apple Speech and the language is ready (D56). | At Stop, when its input ends. | 16 kHz samples on stdin, from a feeder thread that reads the growing WAV. | JSON lines on stdout. The app writes them to `state/live-transcript.jsonl`. |
| **Calendar refresh** (`calendar/refresh.rs`) | The app, at launch. | Quit. | Every 5 minutes for each source, after a wake, and when Settings opens, it asks the provider of each calendar link and each account. While the switch in Settings → Calendar is off, it asks nobody (D118). | `state/calendars/<source>.json`, and one notification when a source ended. |
| **Calendar watcher** (`calendar_watch.rs`) | The app, at launch. | Quit. | Every 30 s, when setup is done, nothing records and the switch is on, it looks for meetings that start within a minute or started up to 5 minutes ago (`calendar::events`). Links and accounts come from `state/calendars/`, the calendars of the Mac from the helper. The start page asks the same for the rest of the day, each minute while it shows (D123). | At most three offers at one time: the `calendar-upcoming` event, and one notification. `state/offered.json` has a hash of each, for a day, so a restart does not offer it again. It records nothing until the click (D67). |
| **Call detector** (`calldetect.rs`, with `micwatch.rs` on Windows and `micwatch_mac.rs` on macOS) | The app, at launch. One thread. | Quit. | Every 5 s. macOS: the process objects of Core Audio, and the name of each process with an open microphone. Windows: the audio sessions of the active microphones, and the process list when a session is active. It opens no audio stream. | The `call-detected` or `browser-mic` event and a notification. Also `state/extend.sentinel`, which resets core's silence timers, once a minute while a call records and a call program or a browser uses a microphone (D119). It asks nothing when the calendar offers a meeting at that time. |
| **Phone folder thread** (`inbox.rs`) | The app, at launch. It sleeps while Settings → Phone recordings is off. | Quit. | Every 10 s, while nothing records: the names, sizes and times in the folder that the user chose. It opens a file only to add it (D108). | A copy of each new file, as in "An added recording" (section 4). Nothing in the folder. |
| **Voices thread** (`voicesagain.rs`) | The app, one minute after launch, when a saved voice is of an earlier voice model (D144). | When each voice is made again or cannot be. A Quit ends it, and the next launch goes on. | With the lowest priority, and never while something records or is processed or on battery: the meetings where the user named the person, and some seconds of their audio. | The new voices in `~/.minutes/voices.db`, and `state/voices-again.json`. For a compressed recording, a WAV in `state/` for a moment. Nothing in the meetings folder. |
| **`calendar-events`** (the EventKit helper, macOS) | Margin, for the watcher, at Start and for Settings (`calendar/system.rs`). It is a short-lived child process, and Margin stops it after 3 s. Core has a use for it only when a job has no event, and Margin gives each job one. | When it prints the events. | The calendars of the Mac, through EventKit. | JSON lines on stdout. It never asks for access. |
| **Processing worker** (`processing.rs`) | `processing::spawn_worker`: at Stop, at Retry, at launch when a job is waiting, and when the watcher finds a queued job with no worker for 5 polls. It is the same binary with `--process-queue-worker`, with `state/` as its working directory, in its own process group. | When the queue is empty. It is meant to outlive the app (D55). | `state/jobs/`, the audio, `config.toml`, the models. | The meeting file, job records, `state/job-facts/<job>.json`, `state/logs/margin.log`. `state/logs/margin-worker.log` gets only what the process prints outside of the log (a native crash). |
| **Core worker roles** | Core, which runs the same binary again. `main()` checks for the role before anything else. Core starts the audio decode role only from a binary that is named `minutes`, so in Margin it never runs, and `decode.rs` makes the WAV (D108). The policy projection role does nothing on macOS. | When the one task ends. | Its input pipe. | Its output pipe. |
| **Claude job** (`claude_job.rs`) | The app, for each summary and each title, also with no folders and with Ollama (D107, D133). The same binary with `--claude-job`, in `state/claude-run/`. Core runs in it and starts `claude`. | When the summary ends, when the meeting moves, or when the app ends. | One meeting file, the summary instructions. | The meeting file (core's rewrite). |
| **Claude relay** (`claude_job.rs`) | Core, in a Claude job, once for each part of a meeting. Core takes the script `state/claude-relay/claude` for the CLI, and the script starts Margin with `--claude-relay`. It checks the account, then starts the real `claude`. | When `claude` ends. | The prompt from core. | Nothing. |
| **`claude` CLI** (`chat.rs`, core) | Ask runs `claude -p` with read-only tools in one folder, or in the meetings folder when there are no folders. Core runs the summary engine `claude` with no tools. Each start asks `wall.rs` for the folder and the account (D107). | When the answer or the summary ends, or when the user stops Ask. | The meeting files of the folder (Ask). | Nothing in the meetings folder. Ask keeps its own thread in `state/chat/`. |
| **MCP server** (`mcp.rs`, `mcp_guard.rs`) | A Claude program that the user connected to a folder (D113). The same binary with `--mcp --connection <id>`. It opens no window and takes no lock. | When its input closes, which the Claude program does. | `folders.json`, and the meeting files of the one folder, through the checks of the connection. | The time of the last read in `mcp-reads/`. Nothing else. |
| **Ollama** | The user. Margin never starts it. | The user stops it. | Core calls `ollama_url` over HTTP for a summary. Margin also asks it for the model list. | Nothing. |
| **`margin --dev`** (`devcli.rs`, `devserve.rs`) | A developer, or the e2e pass. | The command ends. | As the app, but with `MARGIN_HOME` and `HOME` set to a temporary folder. | The same files, in that folder. |

Facts that the table does not show:

- The worker runs with summaries off (D40). Margin writes the summary later, in a
  Claude job, so a long meeting is readable as soon as the transcript is ready.
- Only one process holds the model at a time (`modellock.rs`, D114). The locks are
  `state/model.lock`, which the holder of the model holds, and `state/model.want`, which the
  worker holds while it waits for the model or has it. The system frees a lock when its
  process ends. The live transcript model is smaller and has no lock.
- While a job runs, the worker holds a power assertion that stops idle sleep, and it lets
  the display sleep (`power.rs`, D97). A closed lid still sleeps the Mac and pauses the job.
- The worker records the facts of each job (stages, time asleep, what core did with the
  rolling pieces) in `state/job-facts/<job>.json`. The app writes the Stop facts to it, and the
  worker may write it first. Each write merges under a file lock (`jobfacts.rs`, D98). The processing view and the meeting's
  Details show them (section 4).
- The worker logs one line when it ends, with its exit code and the number of jobs it ran
  ("processing worker finished"). A panic hook logs a panic through tracing before the
  default hook runs. A worker with no end line was killed or crashed (D100,
  `processing::run_worker_mode`, `install_panic_hook`).

## 2. Who owns what

| Part | Owns | Where |
|---|---|---|
| **Margin** | Settings it adds to core's config, its own preferences, drafts, chat threads, logs, model downloads, the recording chip, the job watcher. | `app_root` = `~/Library/Application Support/Margin` (`$MARGIN_HOME` in tests, `%LOCALAPPDATA%\Margin` on Windows). Inside it: `config.toml` (core's file, Margin writes it), `prefs.json`, `folders.json` (the folders with their rules, accounts and connections, D107, D113), `calendars.json` (the calendar sources, their ticks and folders, never a link or a key, D118), `mcp-reads/` (the last read of each connection), `mcp-dead/` (the ids that ended, kept by a Reset), `locks/` (locks between Margin processes, `locks.rs`), `drafts/`, `state/` (with `state/wall`, the second sign that folders are in use). |
| **Margin, in `state/`** | Core's `MINUTES_HOME` and `MINUTES_DATA_DIR` point here (D3, `paths::install_env`). | `state/model.lock` and `state/model.want` (D114), `state/speakers.lock` (a worker keeps its speaker model, D149), `state/jobs/` (job records, the audio of queued jobs, checkpoints), `state/jobs/archive/` (finished job records), `state/models/` and `state/models/diarization/`, `state/job-facts/` (one file for each job, mode 0600), `state/calendars/` (the events of yesterday and the next 7 days for each calendar link and account, mode 0600, D118), `state/home-notes.json` (the messages of the start page that the disk does not show, D134), `state/offered.json` (a hash of each meeting that was offered), `state/meeting-questions.json` (the open "Is this…?" questions with their events, a week at most, mode 0600, D118), `state/logs/` (`margin.log`, rotated; see below), `state/chat/`, `state/added/` (the added recordings by content, and the phone folder's list of files it leaves alone, D108), `state/added-copy.json` and `state/added.lock` (the copy and the lock of that list), `state/missing-audio/` (the parts that each meeting misses, D117), `state/vocabulary.toml`, `state/.minutes/templates/` (the summary instructions), `state/current.wav`, `state/live-transcript.jsonl`, pid files. |
| **Margin, in `drafts/`** | Anything typed or kept before the meeting file is final. | `current.md` (notes while recording), `<job>.md` (notes draft), `<job>.live.json` (live transcript draft), `<job>.title` (the title typed or changed after the first piece started, until the meeting is ready, D96), `<job>.untitled` (no title at Stop), `<job>.folder` (a folder chosen while core still works, or the folder of the Note that the meeting comes from), `<job>.restricted` (the meeting gets the mark of its Note, D108), `<job>.lost.json` (the times when a side was lost, D117), `<job>.event` (the event that the user clicked, or the events to ask about, with the addresses, until the meeting is ready, D118), `<job>.new` (the job is not over for Margin, D132), `summary-<hash>.json` (notes typed during a summary). |
| **Margin, in the meetings folder** | Edits to the `## Notes` section, the title, speaker names and action items. It keeps the frontmatter and the other sections byte for byte. | The folder from Settings (default `~/Documents/Meetings`): `<meeting>.md`, `<folder>/<meeting>.md`, `Hidden/<meeting>.md`, and `failed-captures/` for audio from an interrupted recording, and after a Reset the title and the notes that belong to it (D134). |
| **minutes-core** (compiled in) | The pipeline: capture, transcription, speakers, the meeting file format, job records, the voices database, the config schema. | The meeting file format and `~/.minutes/voices.db`. Core always uses `~/.minutes/voices.db`, so Margin shares that one file with the Minutes app (AGENTS.md). |
| **The OS** | The microphone and System Audio Recording permissions, the Core Audio process tap, notifications, the login item (a LaunchAgent that Margin writes), the Trash, sleep. On Windows the login item is a value of the `Run` key of the user, or the startup task of the Store package (D119). | TCC database, `~/Library/LaunchAgents/`, the system Trash, the Keychain or the Credential Manager (the links and keys of calendars, D118). |
| **`claude` CLI** | Its own sign-in and settings. | The user's `~/.claude` and its install path. Margin looks in a few places and then asks a login shell (`summaries::find_claude`). |
| **Ollama** | Its models and server. | `ollama_url` in the config. |
| **Obsidian, iCloud, OneDrive** | The sync of the meetings folder, and the vault around it. They can change a meeting file while Margin runs. | The meetings folder. When notes changed there and in Margin, both stay (`processing::restore_notes`). |

## 3. How each part updates

| Part | How it updates |
|---|---|
| **Margin** | The updater (`updater.rs`, D38). It checks `latest.json` on GitHub Releases 20 s after launch and then every 6 hours. It downloads in the background and verifies the minisign signature against the `pubkey` in `tauri.conf.json`. It installs on "Restart to update" or on Quit. On macOS a small helper opens the new version when the old one has ended (`relaunch.rs`, D139). It never installs during a recording. The Microsoft Store and a build folder do not self-update. See [releasing.md](releasing.md). |
| **minutes-core** | Compiled into the binary. It changes only with a Margin release. The move to a new ref goes through `scripts/bump-upstream.sh` (see [Updating minutes-core](development.md#updating-minutes-core)). The upstream-bump workflow opens a pull request for each new upstream release. |
| **`calendar-events`** | Built by `build.rs` from `calendar/calendar-margin.swift` and the script in the pinned core checkout, and bundled beside the binary (`bundle.externalBin`). Margin's part answers Margin's questions and ends before core's part. It updates with Margin. |
| **Calendars access** | `calendar_access.rs` and `calendar/calendar-access.swift`, which `build.rs` links into the app. The helper only reads the status, so the app asks macOS in its own process. Adding the calendars of the Mac asks first, in the foreground, and saves only when the answer is full access. The QA bridge and `--dev` refuse it. |
| **Links and keys of calendars** | `calendar/secrets.rs`. The Keychain or the Credential Manager, one entry for each source. With `MARGIN_HOME`, and in `--dev`, they are only in memory. |
| **`margin-speech`** | Built by `build.rs` with `xcrun swiftc` and bundled in the app (`bundle.externalBin`). It updates with Margin. |
| **Models** | They download separately into `state/models/` (`models.rs`), in onboarding and in the background when a Margin version needs one that an earlier version did not. They never change with a Margin update. |
| **`claude`, Ollama, Obsidian, sync clients** | They update on their own. Margin does not pin or check their versions, except that Ask reads `claude --help` and reports a version that is too old (`chat.rs`). |

## 4. The life of a meeting

The file names use `<job>` for the job id and `<meeting>.md` for the meeting file.

### Start (`recorder::start`)

1. The UI, the menu bar or the shortcut calls `start_recording` (`commands.rs`).
2. `ensure_permissions` asks for the microphone and, for a call, System Audio Recording
   (`permissions.rs`). A refusal ends here with a message.
3. If Settings chose Apple Speech, `applespeech::ready` checks the language. When it is not
   ready, a toast says so and the live transcript uses Whisper (D56).
4. `session_config` loads `config.toml` and sets the microphone, the capture backend and
   the live model. With Apple Speech on, core's own live transcript is off.
5. Core's `preflight_recording` runs. A blocking reason ends Start. Other recordings,
   live transcript and voice sessions are refused here too.
6. A capture left by a crash moves to `<meetings>/failed-captures/` so it is not
   processed under this meeting's title.
7. The app writes `state/recording.pid`, and removes `drafts/current.md`.
8. The capture thread (`margin-capture`) starts. It writes `state/current.wav`. A call
   also writes the stems `state/current.voice.wav` and `state/current.system.wav`.
9. `rolling::start` starts the rolling thread with the title from Start. The thread makes
   the decode hints when it starts its first piece, from the title then. They hold for
   the whole meeting (D96). The hints get the event of the message that the user clicked.
   After a start by hand they get none (`calendar_lookup.rs`, D105, D118). A thread beside it
   reads the calendars once, at Start, for the question "Is this…?" (`calendar/suggest.rs`).
10. `applespeech::start` starts one `margin-speech` for each source, when Apple Speech is
    on. Without it, core's sidecar thread writes `state/live-transcript.jsonl`.

### During the meeting

1. The notes go to the recorder on each change and to `drafts/current.md`, so a crash
   keeps them (`set_notes`).
2. A ticker (every 500 ms) reads the new live transcript lines, guesses You and Them from
   the stem loudness, and emits `recorder-tick`. The main window, the menu bar and the chip
   follow these events (`main.rs` `route`, `chip::sync`).
   The ticker also checks that the capture is alive (D99, `capturewatch.rs`). Once each
   second it reads the sizes of the recording files, and for a call the level of the last
   second of each stem. It feeds core's `RemoteSilenceDetector` with the levels. It also
   applies its own stall rule: when no file grew for 15 s, Margin says that it receives no
   audio. Before the first growth it waits 30 s after Start. A gap of more than 5 s between
   two ticks (sleep) starts the clock again. A problem sets `RecorderView.capture_alert`,
   one sentence that the live view and the chip show. A system notification goes out for a
   stall, and for a call where the other side was never heard. It does not go out when the
   other side was heard and then fell silent. A second notification for a stall waits
   5 minutes. The alert clears when the audio comes back.
   The check shows a problem and does not repair it.
   It also reads the new lines of core's log for a device that stopped, and the last second
   of each stem (in person, of the recording) for exact zeros after that (D117, D138). A side
   that is not recorded sets `capture_alert`, a side that is back sets `capture_note`, and
   a call has a level for each side in `sides`. After Stop, `missingaudio.rs` finds the
   missing parts in the audio beside the meeting and keeps them in `state/missing-audio/`.
   On Windows the ticker also shows core's warning, one minute before a silent recording stops. Core gives
   the warning to `tracing`, and a layer in `silencewatch.rs` keeps it for the ticker (D142).
   macOS shows the notification of core.
3. The rolling thread transcribes the oldest unfinished piece of each source, at utility
   priority. Core's `SpanPlanner` hears each source and says where a piece ends (D145). One
   `SpanTranscriber` serves both sources and keeps the model loaded until the thread ends. The
   thread never stops for being behind (D95). It makes a piece again when the settings or the
   vocabulary file change (D60, D96).
   The thread gives core one piece at a time. Before it loads the model, it takes the
   model lock. While a worker wants the model, the thread gives the model up after its
   piece, and waits. The recording does not wait. The live view then says that Margin catches
   up after the last meeting (D114).
4. The recorder gives each new title to the rolling session (`Session::set_title`). Before
   the first piece starts, the title is the title for the hints. After that, a new title
   does not change the hints. The recorder keeps it as the current title.
5. A recording can end without a Stop click: the capture thread returns, for example at
   silence auto-stop, at the maximum length, at low disk space or after a capture error.
   The ticker then runs the same stop as a click, so the audio is saved and queued. It
   emits `recording-ended`, sends a notification with the reason ("Margin stopped
   recording", or "The recording was not saved" when Stop failed) and brings the main
   window forward. The notification does not show when the window is in front and
   focused (`notify::show`). The window also shows a toast.

### Stop (`recorder::stop_session`)

1. The rolling thread is told to make no new piece. The capture thread is told to stop and
   joined. Core joins its live transcript sidecar in that thread, so the live model is free
   here. Notes and title from the UI replace the last debounced values. While a piece still
   runs, the recorder view says `finishing`, and the app says "Finishing the last minutes".
2. The `margin-speech` helpers get up to 10 s to deliver their last lines.
3. The rolling thread finishes its piece. Stop waits at most
   20 s. The thread drops the model, logs "rolling transcription released the model" and
   gives up the model lock. Its finished pieces become a transcript checkpoint. When the 20 s
   end first, the job goes on without that piece, and the worker waits for the lock, at most
   25 minutes.
4. The last live lines are read. A recording under one second is discarded.
5. Core's `queue_live_capture_with_transcript_checkpoint` makes the job. It moves the
   audio to `state/jobs/<job>.wav` (and the stems), writes `state/jobs/<job>.json` and the
   checkpoint. When the checkpoint has pieces, the job carries the title that their hints
   came from (the title when the first piece started), because core makes the final
   decode hints from it. For the same reason, it carries the calendar event that the hints
   came from (D105). Without pieces, the job carries the title at Stop (D96) and the event
   of the message. A job always has an event, and after a start by hand it is empty, so core
   reads no calendar (D118).
   `drafts/<job>.event` keeps what decides the folder.
6. Margin writes the job facts (`state/job-facts/<job>.json`, D98). The audio left for
   each source at Stop is in them. The worker may have written the file already. The write
   merges with it under a file lock.
7. Margin writes the drafts: `drafts/<job>.md` (notes), `drafts/<job>.live.json` (the live
   transcript, shown as the draft transcript, D44), and `drafts/<job>.title` when the
   title changed after the first piece started, or `drafts/<job>.untitled` when there was none.
8. `processing::spawn_worker` starts the worker if none runs.

### An added recording (`added::Desk::add`, D108)

There is no Start and no Stop. For each file, one at a time:

1. `audiofile::check` reads the header. A file that cannot work ends here with a sentence.
2. Margin copies the file to `state/added/<id>.part` and takes the SHA-256 of what it reads.
   When the size or the time of the source changed during the copy, the copy goes. From here
   to the end the file lock `state/added.lock` keeps other Margin processes out.
3. The SHA-256 is compared with `state/added/added.json`. A known one ends here.
4. A compressed file becomes a mono 16-bit WAV (`opusfile.rs`, `decode.rs`). A WAV with false
   lengths in its header gets the true ones (`wavfile.rs`).
   Margin writes the entry to that file, moves the audio to `state/jobs/added-<id>.<type>`,
   queues the job `added-<id>`, and notes in the entry that it is queued. The
   job has the date of the recording and no finish time, so no view speaks of *Stop*.
5. `processing::spawn_worker` starts the worker if none runs.

At launch, before the job watcher starts, `added::recover` deletes the `.part` files. It
queues an entry that has its copy and no job, and forgets an entry whose copy was still a
`.part` file.

A recording under 3 minutes is queued as core's memo type, a Note. The worker then skips the
speakers. `voicenote::to_meeting` copies the audio of a Note to `state/jobs/` and queues it as
a new job, `from-<job of the Note>`. The Note does not change. The meeting goes to the folder
of the Note, and gets its mark `sensitivity: restricted`. Both kinds of job have an empty
calendar event, so core looks up none and no rule of a folder applies.

`nooverwrite::guard` runs in the worker at each stage of every job, before core goes on. It gives
a free name to a sound file that lies where core will put the audio of the meeting.

### The worker (`processing::run_worker_mode`)

1. The worker installs the panic hook, sets summaries off (D40), takes the power assertion
   (D97) and calls core's `process_pending_jobs`. When core says that a job transcribes, the
   worker takes the model lock before core loads the model. It gives the lock back when the
   transcript is done or the job failed (`processing::follow_model`, D114). It records each stage in the job facts,
   and a thread of the worker counts the seconds that the Mac sleeps (D98).
2. Core transcribes. It uses each piece of the checkpoint whose audio digest and settings
   match, and transcribes the rest. It transcribes any range whose piece does not match
   again (D47).
3. Core writes the meeting file `<meetings>/<meeting>.md` and sets the job to
   `transcript-only`. The window opens the meeting at this point (D42).
4. Core separates speakers and rewrites the file once. It uses `~/.minutes/voices.db` and the model in
   `state/models/diarization/` that `speakermodel::choose` gave when the worker started (D149). The job moves to `state/jobs/archive/<job>.json` as
   Complete or NeedsReview.
5. Until this ends, speaker, title, action item, summary and Trash edits are refused
   (`ensure_not_processing`), because core's last rewrite fails if the file changed.
6. When the queue is empty, the worker logs its end line and exits (D100).

### After the job (`processing::spawn_watcher` and `finish`)

The watcher polls the job files once a second. Core moves the audio beside the meeting after
it says that the job is complete, so the watcher waits for that, for 2 minutes at most
(`processing::audio_on_its_way`). For a job that ended, it does these:

1. `settle_title` puts the title from `drafts/<job>.title` into the frontmatter and
   removes the marker. The file name stays (D59, D96).
2. `restore_notes` puts `drafts/<job>.md` into the `## Notes` section. When the section
   changed outside Margin since core wrote it, the lines of the draft that are not there go
   to its end. Then it removes the draft. `voicenote::settle_mark` writes the mark of a
   restricted Note.
3. `placement::place` moves the meeting to its folder: the one that the user chose while
   core worked, or the one that the calendar and the invited people of the clicked event give
   (`drafts/<job>.event`, `calendar/merge.rs`, D118). A start by hand stays in Not sorted, and
   the open question goes to `state/meeting-questions.json`. Until then it is in Not sorted,
   and no Claude account can read it (D107). A move updates the path
   of the audio in the job record and the entry in `state/missing-audio/` (`moves.rs`). Then it
   removes `drafts/<job>.live.json` and `drafts/<job>.untitled`.
4. It emits `meeting-ready`, and a "Meeting ready" notification (`notify.rs`). A click on
   the notification opens the meeting.
5. `summaries::summarize_in_background` writes the summary with the engine from Settings,
   through core's `resummarize`, in the app process, or in a Claude job with the account of
   the folder (D107). With no title at Stop, the engine then
   names the meeting in the frontmatter (D59). Notes typed during the summary wait in
   `drafts/summary-<hash>.json` (D40).
6. The audio retention runs (`corecfg::audio_cleanup`).

### Failures

- A job that fails ends as Failed. Core keeps its record and its audio. The watcher sends
  one notification, "A meeting couldn't be processed", and the drafts stay. A click on the
  notification brings the window forward and sends `open-job` with the job id. The UI then
  opens the job (`App.tsx`). It reads the job list again first, because the job can be
  missing at a cold start.
- A failed job stays in the sidebar (`listedJobs` in `src/jobs.ts`) until the person
  retries it or dismisses it. The processing view shows the reason, "Try again" and
  "Dismiss" (D100).
- Dismiss calls `dismiss_job`, which calls core's `dismiss_job_notice`. Core sets
  `notice_dismissed_at`, and `JobView.dismissed` is true. The job and its audio stay, and
  a retry still works. The sidebar stops listing the job.
- Retry (`retry_job`) calls core's `requeue_job` and starts the worker. D55 records that a retry
  transcribed a call again from the start at core 209265f. Core v0.34 continues where the
  final pass stopped, and keeps a checkpoint file for the job. Margin did not test this
  ([open-risks.md](open-risks.md)).
- A job whose worker died goes back to the queue on the next poll (core's `list_jobs`).
  The watcher starts a new worker. The log has no "processing worker finished" line for the
  worker that died.
- A failed job that already wrote the file gets a copy of the notes draft in the file
  (`copy_notes_to_failed`). The draft and the title marker `drafts/<job>.title` stay until
  a retry succeeds (D96).
- At the next launch, summary notes drafts that a Quit left go into their files
  (`recover_notes_drafts`), and a job that was waiting starts a worker.

### Where the UI shows these facts

| What | Where | Source |
|---|---|---|
| A call-audio problem while recording | The live view and the chip ("Call audio problem") | `RecorderView.capture_alert` (`capturewatch.rs`) |
| Rolling transcription is behind or stopped | The live view, and the chip tooltip | The `rolling` event and `RecorderView.rolling` (`facts.ts`) |
| Why a job takes long, and "Margin keeps your Mac awake" | The processing view while a job works | `job_facts` (`facts.ts`, `ProcessingView.tsx`, D97, D98) |
| This computer is too slow for the model | Settings → Transcription, the processing view and Details | `model_speed`, `compute_per_sec` (`models.ts`, D152) |
| The text of a problem report | *Report a problem* in Settings → About, on a failed job and in a meeting's menu | `report_text` (`report.rs`, D153) |
| The facts of the job that wrote a meeting | The meeting's Details, and "Copy diagnostics" in its menu | `meeting_facts`, `diagnostics_text` (`MeetingView.tsx`) |
| A meeting whose audio was not recorded in full | A notice on the meeting | `MeetingDetail.capture_notice`, made in `capturenotice.rs` from the `recording_health` frontmatter (D99) |
| The title typed after the first piece started, before the meeting is ready | The sidebar, the processing view and "Meeting ready" | `drafts/<job>.title` (`processing::shown_title`, D96) |

### The logs (`logs.rs`, D100)

- `margin.log` holds the tracing of the app and of the worker. At the start of the app,
  not of the worker and not of `margin --dev`, Margin renames it to `margin.log.1` when
  it is larger than 5 MB. Three older files stay. Nothing rotates the log while the app
  runs, so it can grow past 5 MB. A worker that started before the rename keeps writing to
  `margin.log.1` until it ends.
- `margin.log` and `margin-worker.log` have mode 0600, because a path in a log holds a
  meeting title. Margin changes the mode of an older file at its start, and of every rotated file.

## Where this page and the other docs disagree

- D47 says the rolling thread stops when it is 8 minutes behind. D95 replaced that, and
  D47 has no note. `rolling.rs` follows D95.
- D52 says Best keeps up. D95 gives the real-use numbers against it, and D52 has no note.
- [development.md](development.md) says the backend "calls minutes-core in-process". That is
  true for the app, and it is not true for the worker, which is the same binary in a
  second process.
