# Architecture

This page says which process runs what, who owns which file, how each part updates, and
what happens to a meeting from Start to the finished file. It describes Margin 0.0.12 with
minutes-core at commit `209265f`. Decisions are linked by number ([DECISIONS.md](../DECISIONS.md)).

When a change moves work to another process, adds a file, or changes a step below, change
this page in the same commit.

Names: "Margin" is the app. "Core" is minutes-core, the upstream library that Margin
compiles in. A "job" is core's record of one recording that waits for or goes through
processing. A "piece" is a span of about 2 minutes that rolling transcription makes during
the meeting. A "meeting file" is the Markdown file in the meetings folder.

## 1. The processes

```
 Margin app process (Tauri)                      started by the user, or at login
 +-----------------------------------------------------------------------------+
 | main window    chip window    menu bar item    job watcher    updater       |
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
| **App** (`main.rs`) | The user, or the login item with `--at-login`. It starts in the menu bar then. | Quit. A Quit while recording saves the recording first. A Quit while a job runs asks first (D55, `tray::quit`). Closing the window only hides it. | Everything below. | `state/logs/margin.log`, `prefs.json`, `config.toml`, `drafts/`, the meeting files, `state/chat/`. |
| **Window and chip** (`chip.rs`, `src/chip/`) | The app. The chip is a second webview (`chip.html`). | The chip hides when the main window is visible (D53). | Recorder events from the app. | Nothing on disk. |
| **Capture thread** (`recorder.rs`) | The app, at Start. It runs core's `record_to_wav_with_lifecycle`. | At Stop. | The microphone, and for a call the Core Audio process tap. | `state/current.wav`, and for a call `current.voice.wav` and `current.system.wav`, `state/recording.pid`. |
| **Core live transcript sidecar** | Core, inside the capture thread, as a thread. Off when Apple Speech is on. | At Stop. | The growing recording. | `state/live-transcript.jsonl`. |
| **Rolling thread** (`rolling.rs`) | The app, at Start. | At Stop (it gets at most 20 s to finish one piece). It also ends early for a real failure (D95). | The growing stem files, `config.toml`, `vocabulary.toml`. | Pieces in memory only. At Stop they go to core as a checkpoint (`state/jobs/<job>.checkpoint.json`). |
| **`margin-speech`** (`applespeech.rs`, `src-tauri/speech/`) | The app, at Start, one process for each audio source. Only when Settings → Recording → "Live transcript" is Apple Speech and the language is ready (D56). | At Stop, when its input ends. | 16 kHz samples on stdin, from a feeder thread that reads the growing WAV. | JSON lines on stdout. The app writes them to `state/live-transcript.jsonl`. |
| **Processing worker** (`processing.rs`) | `processing::spawn_worker`: at Stop, at Retry, at launch when a job is waiting, and when the watcher finds a queued job with no worker for 5 polls. It is the same binary with `--process-queue-worker`, with `state/` as its working directory, in its own process group. | When the queue is empty. It is meant to outlive the app (D55). | `state/jobs/`, the audio, `config.toml`, the models. | The meeting file, job records, `state/job-facts/<job>.json`, `state/logs/margin-worker.log`. |
| **Core worker roles** | Core, which runs the same binary again. `main()` checks for the role before anything else. The audio decode role runs on every platform. The policy projection role does nothing on macOS. | When the one task ends. | Its input pipe. | Its output pipe. |
| **`claude` CLI** (`chat.rs`, core) | Ask runs `claude -p` with read-only tools in the meetings folder. Core runs the summary engine `claude` the same way for a summary. | When the answer or the summary ends, or when the user stops Ask. | The meeting files (Ask). | Nothing in the meetings folder. Ask keeps its own thread in `state/chat/`. |
| **Ollama** | The user. Margin never starts it. | The user stops it. | Core calls `ollama_url` over HTTP for a summary. Margin also asks it for the model list. | Nothing. |
| **`margin --dev`** (`devcli.rs`, `devserve.rs`) | A developer, or the e2e pass. | The command ends. | As the app, but with `MARGIN_HOME` and `HOME` set to a temporary folder. | The same files, in that folder. |

Two facts that the table does not show:

- The worker runs with summaries off (D40). Margin writes the summary later, in the app
  process, so a long meeting is readable as soon as the transcript is ready.
- While a job runs, the worker holds a power assertion that stops idle sleep, and it lets
  the display sleep (`power.rs`, D97). A closed lid still sleeps the Mac and pauses the job.
- The worker records the facts of each job (stages, time asleep, what core did with the
  rolling pieces) in `state/job-facts/<job>.json`. The app writes that file once, at Stop,
  before it starts the worker (`jobfacts.rs`, D98).

## 2. Who owns what

| Part | Owns | Where |
|---|---|---|
| **Margin** | Settings it adds to core's config, its own preferences, drafts, chat threads, logs, model downloads, the recording chip, the job watcher. | `app_root` = `~/Library/Application Support/Margin` (`$MARGIN_HOME` in tests, `%LOCALAPPDATA%\Margin` on Windows). Inside it: `config.toml` (core's file, Margin writes it), `prefs.json`, `drafts/`, `state/`. |
| **Margin, in `state/`** | Core's `MINUTES_HOME` and `MINUTES_DATA_DIR` point here (D3, `paths::install_env`). | `state/jobs/` (job records, the audio of queued jobs, checkpoints), `state/jobs/archive/` (finished job records), `state/models/` and `state/models/diarization/`, `state/logs/`, `state/chat/`, `state/vocabulary.toml`, `state/.minutes/templates/` (the summary instructions), `state/current.wav`, `state/live-transcript.jsonl`, pid files. |
| **Margin, in `drafts/`** | Anything typed or kept before the meeting file is final. | `current.md` (notes while recording), `<job>.md` (notes draft), `<job>.live.json` (live transcript draft), `<job>.title` (title typed after Start), `<job>.untitled` (no title at Stop), `summary-<hash>.json` (notes typed during a summary). |
| **Margin, in the meetings folder** | Edits to the `## Notes` section, the title, speaker names and action items. It keeps the frontmatter and the other sections byte for byte. | The folder from Settings (default `~/Documents/Meetings`): `<meeting>.md`, and `failed-captures/` for audio from an interrupted recording. |
| **minutes-core** (compiled in) | The pipeline: capture, transcription, speakers, the meeting file format, job records, the voices database, the config schema. | The meeting file format and `~/.minutes/voices.db`. Core always uses `~/.minutes/voices.db`, so Margin shares that one file with the Minutes app (AGENTS.md). |
| **The OS** | The microphone and System Audio Recording permissions, the Core Audio process tap, notifications, the login item (a LaunchAgent that Margin writes), the Trash, sleep. | TCC database, `~/Library/LaunchAgents/`, the system Trash. Margin does not use the Keychain. |
| **`claude` CLI** | Its own sign-in and settings. | The user's `~/.claude` and its install path. Margin looks in a few places and then asks a login shell (`summaries::find_claude`). |
| **Ollama** | Its models and server. | `ollama_url` in the config. |
| **Obsidian, iCloud, OneDrive** | The sync of the meetings folder, and the vault around it. They can change a meeting file while Margin runs. | The meetings folder. Margin checks that notes were not changed outside before it puts a draft in the file (`processing::restore_notes`). |

## 3. How each part updates

| Part | How it updates |
|---|---|
| **Margin** | The updater (`updater.rs`, D38). It checks `latest.json` on GitHub Releases 20 s after launch and then every 6 hours. It downloads in the background and verifies the minisign signature against the `pubkey` in `tauri.conf.json`. It installs on "Restart to update" or on Quit. It never installs during a recording. The Microsoft Store and a build folder do not self-update. See [releasing.md](releasing.md). |
| **minutes-core** | Compiled into the binary. It changes only with a Margin release. The move to a new ref goes through `scripts/bump-upstream.sh` (see [Updating minutes-core](development.md#updating-minutes-core)). The upstream-bump workflow opens a pull request for each new upstream release. |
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
9. `rolling::start` starts the rolling thread with the title from Start. It makes the
   decode hints once, and they hold for the whole meeting (D96).
10. `applespeech::start` starts one `margin-speech` for each source, when Apple Speech is
    on. Without it, core's sidecar thread writes `state/live-transcript.jsonl`.

### During the meeting

1. The notes go to the recorder on each change and to `drafts/current.md`, so a crash
   keeps them (`set_notes`).
2. A ticker (every 500 ms) reads the new live transcript lines, guesses You and Them from
   the stem loudness, and emits `recorder-tick`. The main window, the menu bar and the chip
   follow these events (`main.rs` `route`, `chip::sync`).
3. The rolling thread transcribes the oldest unfinished piece of each source, at utility
   priority. A piece ends where core's chunker resets (`piece_cut.rs`, D49). It never stops
   for being behind (D95). It makes a piece again when the settings or the vocabulary
   file change (D60, D96).
4. A title typed now does not change the hints. The recorder keeps it as the current
   title.

### Stop (`recorder::stop_session`)

1. The capture thread is told to stop and joined. Notes and title from the UI replace the
   last debounced values.
2. The `margin-speech` helpers get up to 10 s to deliver their last lines.
3. The rolling thread finishes (at most 20 s for the piece in progress). Its finished
   pieces become a transcript checkpoint.
4. The last live lines are read. A recording under one second is discarded.
5. Core's `queue_live_capture_with_transcript_checkpoint` makes the job. It moves the
   audio to `state/jobs/<job>.wav` (and the stems), writes `state/jobs/<job>.json` and the
   checkpoint. The job carries the title from Start, because core makes the final decode
   hints from it (D96).
6. Margin writes the drafts: `drafts/<job>.md` (notes), `drafts/<job>.live.json` (the live
   transcript, shown as the draft transcript, D44), and `drafts/<job>.title` when the
   title changed after Start, or `drafts/<job>.untitled` when there was none.
7. `processing::spawn_worker` starts the worker if none runs.

### The worker (`processing::run_worker_mode`)

1. The worker sets summaries off (D40) and calls core's `process_pending_jobs`.
2. Core transcribes. It uses each piece of the checkpoint whose audio digest and settings
   match, and transcribes the rest. It transcribes any range whose piece does not match
   again (D47).
3. Core writes the meeting file `<meetings>/<meeting>.md` and sets the job to
   `transcript-only`. The window opens the meeting at this point (D42).
4. Core separates speakers, using `state/models/diarization/` and `~/.minutes/voices.db`,
   and rewrites the file once. The job moves to `state/jobs/archive/<job>.json` as
   Complete or NeedsReview.
5. Until this ends, speaker, title, action item, summary and Trash edits are refused
   (`ensure_not_processing`), because core's last rewrite fails if the file changed.

### After the job (`processing::spawn_watcher` and `finish`)

The watcher polls the job files once a second. For a job that ended, it does these:

1. `settle_title` puts the title from `drafts/<job>.title` into the frontmatter and
   removes the marker. The file name stays (D59, D96).
2. `restore_notes` puts `drafts/<job>.md` into the `## Notes` section, unless the section
   changed outside Margin since core wrote it. Then it removes the draft.
3. It removes `drafts/<job>.live.json` and `drafts/<job>.untitled`.
4. It emits `meeting-ready`, and a "Meeting ready" notification (`notify.rs`).
5. `summaries::summarize_in_background` writes the summary with the engine from Settings,
   in the app process, through core's `resummarize`. With no title at Stop, the engine then
   names the meeting in the frontmatter (D59). Notes typed during the summary wait in
   `drafts/summary-<hash>.json` (D40).
6. The audio retention runs (`corecfg::audio_cleanup`).

### Failures

- A job that fails ends as Failed. Core keeps its record and its audio. The watcher shows
  "A meeting couldn't be processed". The drafts stay.
- Retry (`retry_job`) calls core's `requeue_job` and starts the worker. D55 records that a retry
  transcribed a call again from the start. Core 209265f has no resume. A later core
  release may ([open-risks.md](open-risks.md)).
- A job whose worker died goes back to the queue on the next poll (core's `list_jobs`).
  The watcher starts a new worker.
- A failed job that already wrote the file gets a copy of the notes draft in the file
  (`copy_notes_to_failed`). The draft and the title marker stay until a retry succeeds.
- At the next launch, summary notes drafts that a Quit left go into their files
  (`recover_notes_drafts`), and a job that was waiting starts a worker.

## Where this page and the other docs disagree

- [README.md](../README.md) says that after Stop only the last piece or two is left. Rolling
  transcription falls behind on real calls (D95). The wait after Stop is not bounded.
- D47 says the rolling thread stops when it is 8 minutes behind. D95 replaced that, and
  D47 has no note. `rolling.rs` follows D95.
- D52 says Best keeps up. D95 gives the real-use numbers against it.
- [development.md](development.md) says the backend "calls minutes-core in-process". That is
  true for the app, and it is not true for the worker, which is the same binary in a
  second process.
