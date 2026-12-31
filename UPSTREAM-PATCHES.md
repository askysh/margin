# Upstream patches (candidates for PRs to silverstein/minutes)

Each entry: what, why, where. Upstream shipped #11 (transcript checkpoints) in v0.33.0.
It shipped part of #12 and part of #16 in v0.34.0. We work around the others locally. A check of #1, #6, #9, #13, #15 and #17 against v0.34.2
found no change. Margin did not check the rest. Upstream took #26, #45 and #47 in
silverstein/minutes#1628, after v0.46.0. #48, #49, #50 and the Windows part of #37, #44 and #46 are in the
pull request silverstein/minutes#1629. These, #16, #27, #29, #38 to #43 and #52 to #55 are in the core that
Margin pins now (DECISIONS.md D104 and D143). Line numbers are for the commit that the entry
names.

## 1. `voice::db_path()` should honour `MINUTES_DATA_DIR`
- **Where:** `crates/core/src/voice.rs` `db_path()` (v0.32.1 ~line 135). It hardcodes
  `dirs::home_dir()/.minutes/voices.db`.
- **Why:** every other piece of state follows `Config::minutes_dir()` (`MINUTES_DATA_DIR`).
  `voices.db` alone leaks into `~/.minutes`, so a host that isolates its state still shares
  voice profiles with any other Minutes install.
- **Patch:** `Config::minutes_dir().join("voices.db")`, with a one-time fallback that reads
  the legacy path.
- **Workaround:** we share `~/.minutes/voices.db`, and Reset leaves it alone unless asked.
- **On Windows:** `dirs::home_dir()` asks Windows for the profile folder and ignores `HOME`
  and `USERPROFILE`. Core's own `config::home_dir()` reads both, for that reason. So a
  sandbox cannot move `voices.db` at all, and `margin --dev process` in a sandbox wrote
  `C:\Users\<user>\.minutes\voices.db` (2026-11-13). The same is true for the mic-mute
  sentinel (#9). Tests on Windows link the folder into the sandbox (docs/development.md).

## 2. Public model-download API with progress
- **Where:** the CLI's private `download_file` and `cmd_setup` in `crates/cli/src/main.rs`.
  Upstream's Tauri app re-implements the same thing in `commands.rs`.
- **Why:** every GUI host needs "download whisper/VAD/diarization models with a progress
  bar". Today each host copies the URLs and the loop.
- **Patch:** `minutes_core::models::{required_models(&Config) -> Vec<ModelSpec>,
  download(&ModelSpec, &mut dyn FnMut(u64, u64))}` with checksums.
- **Workaround:** our own downloader in `src-tauri/src/models.rs`.

## 3. Ollama summaries: disable "thinking", make the timeout configurable
- **Where:** `crates/core/src/summarize.rs`, the Ollama `/api/generate` request (v0.32.1
  ~line 2997), and `HTTP_TIMEOUT` (~line 3015, a fixed 2 minutes for every LLM call).
- **Why:** reasoning models (qwen3, deepseek-r1, gpt-oss) spend most of their output on
  thinking. On an M-series Mac, qwen3.5:4b runs at about 17 tokens/s. A three-line prompt
  produced 2,889 characters of thinking. A real meeting never finishes inside 2 minutes,
  and the user only sees "provider_error".
- **Patch:** send `"think": false` (Ollama ≥ 0.9 ignores it for models without thinking).
  Add `summarization.ollama_timeout_secs`, defaulting to the current 120.
- **Workaround:** Margin's error message names the cause and suggests a non-thinking model
  or Claude.

## 4. Rename a speaker in the Markdown itself
- **Where:** `crates/core/src/overlays.rs` (`write_speaker_confirmation`) and the CLI's
  `confirm`.
- **Why:** a confirmation is an overlay row bound to the file's sha256.
  - Any later edit (notes, a re-summary) silently drops it for readers that check the
    hash.
  - The Markdown keeps `SPEAKER_1`, so Obsidian never sees the name.
  - The CLI also refuses labels that aren't already in `speaker_map`.
- **Patch:** `markdown::rename_speaker(path, label, name) -> Result<()>`. It would rewrite
  transcript labels and `@label` / whole-word mentions outside `## Notes`, and update
  `speaker_map`, `attendees`, `action_items[].assignee`, `intents[].who` and `people`.
  Then it writes the overlay row against the new bytes.
- **Workaround:** Margin does exactly this in `src-tauri/src/speakers.rs`.

## 5. Tag live-transcript lines with their capture source
- **Where:** `crates/core/src/live_transcript.rs`, the recording sidecar. In dual-source
  call capture, the live whisper thread hears the mixed signal and writes
  `speaker: null`.
- **Why:** core already has the separate voice and system streams. With them, a live UI
  could show "You" and "Them" from facts instead of guesses.
- **Patch:** in dual-source mode, compare per-source energy over each utterance's window
  inside the sidecar and set `speaker` to `"MICROPHONE"` or `"SYSTEM"` (the labels
  `source_transcript.rs` already uses), or `null` when unclear.
- **Workaround:** Margin reads the growing `.voice.wav` / `.system.wav` stems and compares
  loudness for each line (`recorder.rs::guess_speaker`). It works, but has to infer
  timing from the line's write time.

## 6. User templates should follow `MINUTES_DATA_DIR`
- **Where:** `crates/core/src/template.rs` `default_user_templates_dir()` (v0.32.1 ~line
  333). It hardcodes `$HOME/.minutes/templates`.
- **Why:** this is the same leak as #1. A host that isolates its state cannot keep its
  own templates without sharing them with every other Minutes install.
- **Patch:** `Config::minutes_dir().join("templates")`, with a fallback that reads the
  legacy path.
- **Workaround:** Margin writes a project template in `<state>/.minutes/templates/` and
  runs with the state directory as its working directory (DECISIONS.md D14).

## 7. Summary instructions in the config
- **Where:** `crates/core/src/config.rs` `SummarizationConfig`.
- **Why:** a host that wants a "custom instructions" box must write a template file and
  pass its slug to every queued job and every re-summary.
- **Patch:** add `summarization.additional_instructions: String`, applied in
  `build_system_prompt` after the template's own instructions.
- **Workaround:** the project template from #6.

## 8. Vocabulary hints are capped at 8 and sorted by name
- **Where:** `crates/core/src/pipeline.rs` `build_decode_hints` (`decode_phrases(8)`), and
  `transcribe.rs` `whisper_initial_prompt` (12 phrases in total).
- **Why:** when a user lists more than 8 terms of the same priority, the decoder gets the
  first 8 in alphabetical order, not the 8 that matter.
- **Patch:** keep the order the user gave (or a per-entry rank), and make the cap a
  config value.
- **Workaround:** Settings says that the transcriber gets up to 8 of the terms.

## 9. The mic-mute sentinel should honour `MINUTES_DATA_DIR`
- **Where:** `crates/core/src/streaming.rs` `mic_mute_sentinel_path()` (v0.32.1 ~line
  162). It hardcodes `~/.minutes/mic_mute`.
- **Why:** like `voices.db` (#1), a host that isolates its state still shares this file.
  If Margin muted the mic through it, a recording in the upstream app would be muted too.
- **Patch:** `Config::minutes_dir().join("mic_mute")`.
- **Workaround:** Margin has no mute control.

## 10. Pause and resume for a recording
- **Where:** `crates/core/src/capture.rs` `record_to_wav_with_lifecycle`.
- **Why:** a meeting often has a break or an off-the-record part. Today the only choices
  are to stop (and get two meetings) or to keep recording.
- **Patch:** a `pause: Arc<AtomicBool>` beside the stop flag. While it is set, drop
  captured frames (or write silence, to keep stem timing aligned) and pause the live
  transcript. Record the paused spans in the job, so durations stay right.
- **Workaround:** none. Margin has no pause.

## 11. Let a meeting job start from transcript checkpoints (rolling transcription)
- **Shipped upstream in v0.33.0.** Merged as https://github.com/silverstein/minutes/pull/1316
  (merge commit `209265f`, 2026-11-06). Margin moved to the tag v0.34.2 (DECISIONS.md D102).
- **Where:** `crates/core/src/jobs.rs` (`ProcessingJob`, `queue_live_capture_with_recording_health`)
  and `crates/core/src/pipeline.rs` `transcribe_independent_stems` (v0.32.1 ~line 2509).
- **Why:** the job always transcribes the whole WAV after Stop. For a long call that is
  most of the wait: 32 of 39.6 minutes for an 80-minute call. A host that transcribes
  during the recording has no way to hand its work to the job. `write_transcript_artifact`
  accepts text, but it drops the stem-aware speaker labels and the job states.
- **Patch:**
  - A `transcript_checkpoint: Option<PathBuf>` on the job. It points at a JSON file with,
    for each stem, `covered_until_samples` and the `[m:ss] text` lines found so far.
  - In `transcribe_independent_stems`, take those lines, run chunk detection only on the
    samples after `covered_until_samples`, and offset the new lines.
  - Check the checkpoint against the stem's length and model id, and ignore it when it
    does not match.
  - The rest of the pipeline is unchanged. Chunks are independent (`no_context` is on),
    so the result equals the batch pass.
- **Evidence:** docs/research/live-transcription.md, option 2. With 120 s pieces, 12 s of
  transcription is left at Stop for a 60-minute call, at the same WER.
- **Status:** merged upstream as https://github.com/silverstein/minutes/pull/1316. The
  patch as built differs from the sketch above:
  - Core makes the spans itself (`transcript_checkpoint::transcribe_span`), so a host
    cannot drift from the final pass's chunking or settings.
  - Each span has a source, a sample range, a SHA-256 of its samples and a settings
    fingerprint. The final pass reuses only spans that match the final file and settings,
    and transcribes every other range, so a failed piece in the middle is fine.
  - `jobs::queue_live_capture_with_transcript_checkpoint` saves them beside the job.
- **Workaround:** none needed. Until 0.0.4, Margin used the same patch from the
  `askysh/minutes` fork.

## 12. Whisper meeting chunks: reuse the state, flash attention, fewer calls
- **Where:** `crates/core/src/transcribe.rs` `transcribe_whisper_chunk_ranges` (~line 893),
  `transcribe_with_whisper` (~line 1642), `whisper_context_params` (~line 1392).
- **Why:** each VAD chunk is one `full()` call on a new state. So each call reloads the
  Silero VAD model and pays a full 30 s encoder pass. The real 80-minute call made 717
  calls, and a 2 s chunk cost about as much as a 15 s one.
- **Patch:**
  - Make one `WhisperState` per stem and reuse it for every chunk.
  - Set `flash_attn = true` when DTW is not used.
  - Pack neighbouring chunks into one window of up to 30 s, but keep whisper's segment
    timestamps. Do not give a packed window one timestamp: in a call, the mic and system
    lines then interleave in the wrong order.
- **Evidence:** a prototype is in `docs/research/patches/minutes-core-whisper-chunks.prototype.diff`.
  On a 20-minute call: −13% (state reuse), −11% (flash attention), −29% (all three). The
  WER of each stem was unchanged.
- **Status: partly shipped in v0.34.0** (upstream #1345, Whisper decode groups). One call
  now decodes up to 30 s of audio, so there are fewer calls. On a synthetic call of 139 s,
  Margin saw 16 calls at 209265f and 5 at v0.34.2, with the same words. A reviewer
  measured v0.34.1 on 8 minutes of a real call: 91 chunks became 75 calls, and the timing
  was the same as at the pin. Still missing: `flash_attn` (no `flash_attn` in
  core's source at v0.34.2). Margin did not check the reuse of one state for many chunks.
- **Workaround:** none.

## 13. A cap on whisper's temperature fallback for meeting chunks
- **Where:** `crates/whisper-guard/src/params.rs` (`best_of 5`, `temperature_inc 0.2`).
- **Why:** on the real 80-minute call, the 100 slowest calls (14%) took 57% of the
  transcription time, at 20–37 s each for short chunks with few words. That is the fallback
  re-decoding at higher temperatures, five candidates each time.
- **Patch:** `transcription.max_fallback_temperature` (for example 0.4) and
  `transcription.fallback_best_of` (for example 2), with today's values as defaults until
  a test on real meetings shows the quality cost.
- **Workaround:** none.

## 14. Skip or slim the second speaker pass
- **Where:** `crates/core/src/pipeline.rs` `single_stem_speaker_self_attribution`
  (~line 3171), which calls `diarize::diarize(&stems.voice, ..)`.
- **Why:** after the summary, core runs pyannote again on the whole mic stem, only to check
  whether the mic speaker matches the owner's voice profile. It changes no label. It took
  63 s on the 80-minute call, and 18–25 s of that loads and prepares audio that run 1 just
  loaded.
- **Patch:** skip it when no voice profile exists for `identity.name`. Otherwise reuse the
  decoded audio from run 1, and embed only a sample of the mic segments.
- **Workaround:** none.

## 15. The live model should fall back to an installed model
- **Where:** `crates/core/src/live_transcript.rs` `resolve_live_model_path` (~line 2855).
- **Why:** with `live_transcript.model` empty, the sidecar uses the dictation model, "base".
  If only `transcription.model` is installed, every utterance fails. A real 80-minute call
  got 0 live lines, with one warning per utterance and no visible error.
- **Patch:** if the resolved model is missing, use `transcription.model` when it is
  `base` or `small`. Report the failure through the live status once, not per utterance.
- **Workaround:** Margin sets `live_transcript.model` itself.

## 16. A public cut helper for transcript checkpoint spans
- **Where:** `crates/core/src/transcribe.rs` `detect_meeting_vad_chunks` (~line 2387 at
  `209265f`) was `pub(crate)`. The doc of `transcript_checkpoint::transcribe_span` says to
  cut a span in a pause, but core gives no way to find a good cut.
- **Why:** a span gets the same chunks as the final pass only when it starts where the
  chunker resets, on its 100 ms grid from the start of the source. A span that starts
  anywhere else gets other chunks, and whisper gives other words. On a real 80-minute
  call, about 12% of the words were different. To cut in the right place, a host must
  copy the chunker's rules.
- **Patch:** make a cut helper public, for example `transcript_checkpoint::span_cut(pending:
  &[f32], target: usize) -> Option<usize>`, as `capture_checkpoint::span_cut` in
  silverstein/minutes#1319. At least, make `detect_meeting_vad_chunks` public.
- **Status: partly shipped in v0.34.0.** Core now has a public `DecodePlan` with
  `for_growing_source`, `cuts` and `matches_span` (`decode_groups.rs`). Margin cuts at
  `DecodePlan` cuts and no longer copies the chunker (DECISIONS.md D102).
- **New at v0.46:** core plans the final pass with the Silero detector, so a cut from `DecodePlan` alone
  no longer matches. Margin's pinned core has a public `transcript_checkpoint::SpanPlanner`, which gives
  a host the spans of the final pass while the recording grows. It names how it cuts (`planner_id`), and
  it refuses audio with a gap. Its `kept_plans` go into the checkpoint, so the final pass does not hear
  the whole recording again after Stop. Core's own recording uses the same planner. Not sent yet.
- **Workaround:** none. Margin pins a commit that has the patch (D145).

## 17. No Screen Recording warning for a process-tap call capture
- **Where:** `crates/core/src/capture.rs` `evaluate_permission_preflight` (~line 843 at
  `209265f`), which adds `SCREEN_PERMISSION_DENIED_WARNING` (~line 808) for every call
  whose system audio is ready but whose Screen Recording permission is not granted.
- **Why:** a Core Audio process tap (`recording.capture_backend = "core-audio-tap"`) needs
  the System Audio Recording permission, not Screen Recording. Margin records calls that
  way (DECISIONS.md D5). So each Start in Margin logged "Minutes does not have Screen
  Recording permission, so native call capture may not include system audio", and the
  call audio was there. The warning also names "Minutes", not the host app.
- **Patch:** warn about Screen Recording only for the ScreenCaptureKit route. For the
  process tap, check the System Audio Recording permission (TCC
  `kTCCServiceAudioCapture`) and warn about that one. Give each warning a kind (an enum
  next to the text), so a host can filter or reword it without matching the text.
- **Workaround:** `recorder.rs` `is_screen_recording_warning` leaves out warnings that name
  Screen Recording when Margin's own check found System Audio Recording granted.

## 18. Return the summary's title from resummarize
- **Where:** `crates/core/src/resummarize.rs` `resummarize_meeting` (~line 685 at
  `209265f`). The summary call already writes a title (`summarize::Summary.title`), but
  `ResummarizeReport` does not carry it, and `sanitize_llm_title_candidate` and
  `llm_title_passes_quality` in `pipeline.rs` are private.
- **Why:** a host that writes the summary after processing (Margin, DECISIONS.md D40) has
  no summary during processing, so core's title step keeps its fallback title. To name
  the meeting, Margin makes a second model call with `summarize::refine_title` and checks
  the answer with its own rules.
- **Patch:** add `title: Option<String>` to `ResummarizeReport`, cleaned and checked with
  the pipeline's title rules. Or make those two functions public.
- **Workaround:** `summaries.rs` `title_from_summary` (DECISIONS.md D59).

## 19. Windows: say "no microphone" when there is no input device
- **Where:** `crates/core/src/error.rs` `CaptureError::DeviceNotFound`, and the end of the
  input device selection in `capture.rs` (~line 2895 at `209265f`,
  `host.default_input_device().ok_or(CaptureError::DeviceNotFound)`).
- **Why:** the text is "audio device not found — is VB-CABLE installed?". A Windows PC
  with no microphone connected gets this for a plain microphone recording. VB-CABLE is a
  loopback driver, and it has nothing to do with a microphone. `preflight_recording` gives
  no blocking reason for the same PC.
- **Patch:** a "no input device" error with its own text, and a blocking reason in
  `preflight_recording` when the host has no input device.
- **Workaround:** on Windows, `recorder.rs` `ensure_permissions` stops the start with
  Margin's own message when `list_devices_categorized()` is empty.

## 20. Windows: no console window for child programs
- **Where:** `crates/core/src/bounded_child.rs` `configure_process_tree`, the Windows
  version (~line 1335 at `209265f`). It sets `command.creation_flags(CREATE_SUSPENDED)`
  and nothing else. Every `BoundedCommand` goes through it: the summary agent
  (`summarize.rs`), ffmpeg (`ffmpeg.rs`, `pipeline.rs`, `transcribe.rs`, `diarize.rs`) and
  the hooks (`hooks.rs`). `engine_process.rs` `command()` makes a plain `Command` with no
  flags too.
- **Why:** a release build of a Windows app has no console. When it starts a console
  program, such as the `claude` CLI for a summary, Windows opens a console window for
  that program. Core sets no `CREATE_NO_WINDOW` flag anywhere.
- **Patch:** on Windows, `CREATE_SUSPENDED | CREATE_NO_WINDOW` in `configure_process_tree`,
  and `CREATE_NO_WINDOW` in `engine_process::command()`.
- **Workaround:** none for the programs that core starts. Margin sets the flag for the
  programs that it starts itself (`win.rs`): the processing worker, Ask and the `claude`
  checks.
- **Checked on the release build (2026-11-13):** no console window opens when the app
  starts, and none when it records and processes a meeting with summaries off. That path
  starts no console program: the workers are `margin.exe` itself, which has no console.
  A summary with `claude` goes through `BoundedCommand`, so it will open one. Not run:
  the test PC has the owner's real `claude`.

## 21. Windows: a release build compiles whisper.cpp with no optimization
- **Where:** `whisper-rs-sys` 0.15.0 `build.rs`, which minutes-core uses through
  `whisper-rs` 0.16. It sets `CMAKE_BUILD_TYPE=Release` for a release build. The `cmake`
  crate then sets `CMAKE_C_FLAGS_RELEASE` and `CMAKE_CXX_FLAGS_RELEASE` to the flags of
  the `cc` crate, with the optimization flags taken out (`cmake` 0.1.57 `lib.rs`, "The
  visual studio generator apparently doesn't respect `CMAKE_C_FLAGS`"). With the Visual
  Studio generator this replaces CMake's own `/O2 /Ob2 /DNDEBUG`.
- **Why:** every release build of minutes-core on Windows with MSVC gets a whisper.cpp
  with no optimization. On the test laptop the `small` model took 190 s for 46 s of
  audio. With the flags back it takes 13 s. A debug build is fast by accident: the build
  script names `RelWithDebInfo` there, so the `cmake` crate replaces the flags of a
  configuration that the build does not use.
- **Patch:** in `whisper-rs-sys`, do not set `CMAKE_BUILD_TYPE` for a multi-config
  generator, or set the two `_RELEASE` variables to CMake's defaults. Until then, upstream
  can say in its Windows build notes to set the two variables. The build script passes
  each `CMAKE_` variable of the environment to CMake.
- **Workaround:** `scripts/build-windows.sh` sets `CMAKE_C_FLAGS_RELEASE` and
  `CMAKE_CXX_FLAGS_RELEASE` to `-MD -O2 -Ob2 -DNDEBUG`. It also sets `GGML_NATIVE=OFF`,
  so the build does not depend on the CPU of the build PC. A plain
  `cargo build --release` needs the same variables.

## 22. Windows: the `vulkan` feature needs a short build path and `vulkan-1.dll`
- **Where:** `crates/core/Cargo.toml` `vulkan = ["whisper-rs/vulkan"]`, and the text
  that says to prefer Vulkan on Windows. The causes are in `whisper-rs-sys` 0.15.0 and
  whisper.cpp 1.8.3 (`ggml/src/ggml-vulkan/CMakeLists.txt`, the `vulkan-shaders-gen`
  external project).
- **Why:** two things stop a first build or a first run.
  - The shader tool is a CMake project inside the build folder of `whisper-rs-sys`. With
    the folder names of cargo, its paths go past the 260 characters that MSBuild allows,
    also from a short target folder such as `C:\Users\<user>\.margin-vk`. The build stops
    with "The C compiler is not able to compile a simple test program".
  - `whisper-rs-sys` links `vulkan-1` as a normal import. An app with the feature does
    not start on a PC that has no `vulkan-1.dll`. With the DLL and no usable driver, the
    feature works well: whisper.cpp says "no GPU found" and uses the CPU.
- **Patch:** say both in the Windows build notes: build from a target folder with a very
  short path (a `subst` drive works), and ship `vulkan-1.dll` beside the app. In
  `whisper-rs-sys`, a delay-load of `vulkan-1.dll` with a check before the first call
  would remove the second point.
- **Workaround:** `scripts/build-windows.sh` maps the target folder to a drive
  letter while it builds, and puts `vulkan-1.dll` from the Vulkan runtime beside the exe.
- **Measured (2026-11-13, RTX 3070 Ti Laptop GPU):** `large-v3-turbo` runs 20 times
  faster than real time with Vulkan, and 1.05 times on 8 CPU cores
  (docs/development.md, "Whisper on the GPU").

## 23. A setting to keep Whisper off the GPU
- **Where:** `crates/core/src/transcribe.rs` `whisper_context_params()` (~line 1415 at
  `209265f`). It sets `params.use_gpu` to true when a GPU feature is compiled in. The
  config has no field for it.
- **Why:** a build with `vulkan` or `cuda` runs on many graphics drivers. A user with a
  driver that gives a wrong transcript, or that stops the app, has no way back to the
  CPU. On macOS the question does not come up, because Metal is one driver.
- **Patch:** a config field, `transcription.use_gpu`, true by default, that
  `whisper_context_params()` reads.
- **Workaround:** on Windows, Settings has "Use the graphics card". When it is off,
  Margin sets `VK_LOADER_DRIVERS_DISABLE=*` in its own process before anything else runs
  (`win.rs` `whisper_on_cpu`). The Vulkan loader then hides every driver, whisper.cpp
  finds no device and uses the CPU. A change applies at the next start of the app.

## 24. Keep unknown frontmatter keys and the key order when core rewrites a file
- **Where:** `crates/core/src/markdown.rs`, the `Frontmatter` struct (~line 1253 at
  `209265f`), `update_frontmatter` and `set_action_item_status` (~lines 2203 and 2240),
  and `resummarize.rs` (~line 900), which writes the struct back.
- **Why:** core reads the YAML into a struct with a fixed list of fields and writes the
  struct back. A key that core does not know is dropped. That includes `aliases`,
  `cssclasses`, Dataview fields, comments, and core's own pin, `audio_retention: pinned`.
  The order of the keys and their quoting change too. `date` is read as local time, so a
  meeting from another time zone gets a new offset. A title edit, a speaker rename, an
  action-item tick and Summarize again all do this.
- **Patch:** add `#[serde(flatten)] pub extra: serde_yaml::Mapping` to `Frontmatter`, so
  unknown keys survive a round trip. Make `update_frontmatter` and
  `set_action_item_status` change only the keys that differ, and keep the order of the
  keys that were in the file (a mapping that keeps insertion order does this). Keep `date`
  as the text that was read, unless the edit changes it.
- **Workaround:** `src-tauri/src/frontmatter.rs`. Margin does its own edits (title,
  rename, tick) in text and changes only the keys that the edit changes. For Summarize
  again, core writes the whole file and Margin puts the unknown keys back afterwards, each
  one after the key that came before it. Margin cannot fix the order of the keys that core
  knows: they stay in the order of core's new file.

## 25. Make the decode hints of a queued meeting from a given calendar event
- **Where:** `crates/core/src/transcript_checkpoint.rs`, beside
  `decode_hints_for_queued_meeting_at` (~line 248 at v0.34.2), and
  `queued_meeting_decode_hints_for_event` in `pipeline.rs` (~line 7901), which is
  `pub(crate)`. `select_calendar_event` (~line 7644) is private.
- **Why:** a host that makes pieces while it records calls `decode_hints_for_queued_meeting_at`.
  Core then looks up the calendar again in the final pass. The calendar can give the attendees
  in another order, and the settings fingerprint hashes them in the order received, so core refuses
  every piece. On 14 of 26 real meetings the whole call was transcribed twice (D105).
- **Patch:** a public function that does the lookup and the choice once, and returns the event
  with the hints, for example `queued_meeting_calendar_hints(title, pre_context, recorded_at,
  config) -> (Option<CalendarEvent>, DecodeHints)`. The host gives the event to
  `queue_live_capture_with_transcript_checkpoint`, which takes one already. The job also needs a
  way to say "the lookup found no event", because `None` makes core look again. Apart from
  that, sort the attendees in `scripts/calendar-events.swift`.
- **Also for a host with its own calendars** (D118): make
  `queued_meeting_decode_hints_for_event(title, pre_context, event, config, vocabulary)` public.
  Core's lookup is macOS only and knows only EventKit. A host that reads a calendar link, or runs
  on Windows, has the event and can give it to the job. It has no way to get the hints that the
  final pass will make from it.
- **Workaround:** `hints_of` in `src-tauri/src/calendar_lookup.rs` is a copy of that rule. A test
  compares it with core. For "no event" the job gets an event with no title.

## 26. Windows: record what the PC plays, for a call
- **Status:** merged in silverstein/minutes#1628, after v0.46.0 (issue 253).
- **Where:** a new module `crates/core/src/wasapi_loopback/`, and the backend
  `wasapi-loopback` in `system_audio_backend.rs` and `capture.rs`.
- **Why:** core records the other people on a call on macOS only. On Windows a user must
  install a virtual cable.
- **Patch:** WASAPI loopback as a call source. It follows the default output and the output
  for calls, fills idle time with silence, and opens the stream again when a device goes.
- **Workaround:** none. The commit that Margin pins has it.

## 27. Keep Hindi lines in a call that is mostly English
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/whisper-guard/src/segments.rs` `strip_foreign_script`.
- **Why:** the function removes the lines in another script when 70 % or more of the lines
  are in one script, as Whisper invents such lines on silence. It counts Devanagari as
  foreign to Latin. So a call in Hindi and English loses every Hindi line, and the reader
  sees no sign of it.
- **Patch:** Latin and the Indic scripts are never foreign to each other. The other scripts
  are removed as before.
- **Workaround:** none. Margin pins a commit that has the patch.

## 28. Windows: let the host read the recording while it grows
- **Where:** `crates/core/src/capture.rs` (~line 1360 at `1eeef6d`), where the capture locks
  the new WAV file with `fs2::FileExt::try_lock_exclusive`.
- **Why:** on Windows the lock covers the whole file and is mandatory. A read from any other
  handle fails with error 33, also inside the same process. A host cannot read the stems
  while core records. `pid.rs` has a note about the same problem for the PID file.
- **Patch:** on Windows, lock one byte far past the end of the file (`LockFileEx` with an
  offset). It still tells a second recorder that the file is in use, and reads work.
- **Workaround:** `src-tauri/src/growing.rs` reads through a mapped view, which such a lock
  does not stop.
## 29. Tell the host when a capture source is lost and when it is back
- **Where:** `crates/core/src/capture.rs` `record_to_wav_dual_source` and
  `record_to_wav_with_lifecycle`, and `events.rs`.
- **Why:** a host must tell the person during the meeting that a side is not recorded. On
  Windows core writes log lines that name the steps (`wasapi_loopback/notices.rs`). On macOS
  it writes nothing when the Core Audio tap is lost, and a silent tap is the same exact
  zeros as a call where nobody speaks. A dead source is filled with silence, so the file
  does not show it either.
- **Patch:** an event for each source (voice, call) that is lost and that is back, on every
  platform, with the position in the recording in samples. A callback or a public channel is
  better than a line of a log.
- **Status:** in Margin's pinned core as lines of the log, for both systems, not sent yet:
  `microphone_lost`, `microphone_opened`, the `system_audio_*` steps and `recording_part_lost`
  with the side, the start and the end. The event or the callback is still open.
- **Workaround:** `capturewatch.rs` takes exact zeros as the proof for the microphone, and
  reads the steps of `minutes.log` for the call side, and `recording_part_lost` (D117).

## 30. The engine "none" still sends the transcript to the agent CLI

- **Where:** `map_speakers_with_pre_egress` in `crates/core/src/summarize.rs` (v0.34.2).
- **Problem:** with `summarization.engine = "none"`, core calls
  `run_speaker_mapping_via_agent`. It starts `agent_command` (default `claude`) with the
  attendees and the first 3000 characters of the transcript. A user who turned summaries
  off does not expect that.
- **Patch:** return no mapping when the engine is "none", or add
  `speaker_mapping = "off" | "engine" | "agent"` to `[summarization]`, with "engine" as the
  default.
- **Workaround:** `worker_config` in `src-tauri/src/processing.rs` sets `agent_command` to a
  path that does not exist (D107).

## 31. The addresses of the invited people

- **Where:** `scripts/calendar-events.swift` and `CalendarEvent` in
  `crates/core/src/calendar.rs`.
- **Problem:** the helper gives the names of the attendees, not their email addresses. A
  rule such as "`@example.com` goes to Work" needs the address.
- **Patch:** add `attendee_emails: Vec<String>` to the event, from `EKParticipant.url` when
  it is a `mailto:` link, with the organizer.
- **Workaround:** `src-tauri/calendar/calendar-margin.swift` is a part of Margin before core's
  script. It also gives the id of the calendar and the answer of the owner (D118).

## 32. Check the caller's authority before each agent call

- **Where:** `summarize_agent_with_runner` in `crates/core/src/summarize.rs` (v0.34.2).
- **Problem:** a long transcript goes to the agent CLI in parts. A caller that must know who
  is signed in can check only before the first part.
- **Patch:** a `pre_egress` callback before each call, as `map_speakers_with_pre_egress` has.
- **Workaround:** a script stands in for the CLI and checks each time (`claude_job.rs`, D107).

## 33. Let a host say that it handles the audio decode worker
- **Where:** `crates/core/src/audio_decode_worker.rs`, `WORKER_CAPABLE_EXECUTABLES` and
  `resolve_worker_executable` (~lines 265 and 290 at v0.34.2).
- **Why:** without ffmpeg, core decodes m4a, mp3, AAC and Vorbis in a child process. It runs
  the current binary again only when the binary is named `minutes` or `minutes-app`. A host
  that calls `maybe_run_audio_decode_worker` at the top of `main` can do the work too, but
  core fails with "no Minutes binary was found next to this process".
- **Patch:** a public function that the host calls to say that its own binary handles the
  role, for example `audio_decode_worker::host_handles_worker()`. It is safe: the host says it
  in its own process, and a test harness does not say it.
- **Workaround:** `src-tauri/src/decode.rs` makes a WAV before the job is queued (D108).

## 34. Do not write over a sound file when the audio goes beside the meeting
- **Where:** `crates/core/src/jobs.rs`, `preserve_audio_alongside_output` (~line 1517 at
  v0.34.2), for the audio, the stems and the group of a native call. The name comes from
  `resolve_collision` and `collision_filename` in `markdown.rs` (~lines 2171 and 2402).
- **Why:** the name of a new meeting is free when no `.md` has it. The user can delete the
  note in Obsidian and keep the sound. The next meeting with that date and title takes the
  name, and `fs::rename` or `fs::copy` writes over the sound, which can be the only copy.
- **Patch:** choose a name that is free for the `.md` and for each path of
  `meeting_audio_artifact_paths`. In `preserve_audio_alongside_output`, use a rename that does
  not replace, and take the next free name when the place is taken.
- **Workaround:** `src-tauri/src/nooverwrite.rs` runs in the callback of
  `process_pending_jobs` and gives the old files a free name first.

## 35. Windows: a busy program makes Whisper on the CPU many times slower
- **Where:** `crates/core/Cargo.toml`, which uses `whisper-rs` without its `openmp` feature.
  The cause is `ggml_barrier` in whisper.cpp 1.8.3 (`ggml/src/ggml-cpu/ggml-cpu.c`).
- **Why:** without OpenMP, a thread that waits for the others spins and never gives up its
  core. With MSVC the loop has no pause instruction, because it tests `__x86_64__`, which
  MSVC does not define. `whisper_guard::params::num_cpus` starts one thread for each core, up
  to 8. So on a PC with 8 logical cores or fewer, one busy program stops all threads again
  and again. A 2 s call took 17 s.
- **Patch:** turn on `whisper-rs/openmp` for Windows, and say that the app must ship
  `vcomp140.dll`.
- **Workaround:** `src-tauri/Cargo.toml` turns on the feature for Windows (D116).

## 36. Keep a silent call recording for a host that knows about the call
- **Where:** `crates/core/src/capture.rs`, `RecordingSafetyGuard` (~line 296), and the two
  places that give it an intent (~lines 2052 and 2572).
- **Why:** the guard keeps a silent recording only when its intent is Call and a call app
  runs. A dual-source recording gets that intent only with `recording.auto_call_intent`, which
  is off by default. The check of the call app reads the list of processes, so Zoom counts all
  day and a call in a browser never counts.
- **Patch:** give a dual-source recording the intent Call, and let a host say "the call goes
  on" with a function in place of `detect_active_call_app`.
- **Workaround:** `src-tauri/src/calldetect.rs` writes the extend signal once a minute while a
  call program uses the microphone (D119).

## 37. Go on when a microphone or the call side goes away
- **Status:** in Margin's pinned core. The part for a Windows call is sent as
  silverstein/minutes#1629. The part for Mac calls and in-person recordings is not sent yet.
- **Where:** `crates/core/src/capture.rs`, and the new `microphone_recovery.rs`,
  `background_open.rs`, `stream_pace.rs` and `microphone_clock.rs`.
- **Why:** a Bluetooth headset that goes off takes its microphone with it. Core opened it again
  once, or not at all. A call then had no microphone until the end, and an in-person recording
  stopped.
- **Patch:** core opens devices on another thread and tries again until one works. Another
  microphone stands in, and the wanted one comes back when it has sent audio for a moment. The
  file gets silence for the lost time, so both sides stay in step.
- **Workaround:** none. Margin pins a commit that has the patch.

## 38. Look for a call app only when the answer matters
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/capture.rs`, the two recording loops and `RecordingSafetyGuard`.
- **Why:** both loops looked for a call app on each pass. That started `ps` 10 to 20 times per
  second for the whole recording, and on Windows a program that is not there.
- **Patch:** ask only when a call has been silent for almost as long as a limit, at most once
  in 15 seconds, and on another thread.
- **Workaround:** none. Margin pins a commit that has the patch.

## 39. Do not write a sentence twice after the lost-speech retry
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/decode_groups.rs`.
- **Why:** Whisper can write one line over two stretches of speech. The guard for lost speech saw
  no line that starts in the second one, and decoded it again. The words then stood twice.
- **Patch:** a line that a retry repeats goes away, and the other chunks of that line are decoded
  alone, so no word is lost.
- **Workaround:** none. Margin pins a commit that has the patch.

## 40. Decode speech again that Whisper jumps over
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/decode_groups.rs`, `transcribe.rs`.
- **Why:** Whisper can write a few words and give them the time of the whole window of 30 s. The
  rest of the speech in that window is lost, and nothing says so.
- **Patch:** a part with at least 6 s of speech and less than one word per second is decoded once
  more in two halves, cut at a pause. The result wins only when it adds words that Whisper is
  sure of, with no loop.
- **Workaround:** none. Margin pins a commit that has the patch.

## 41. Remove the echo of a loudspeaker by its sound
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/source_transcript.rs`, and the new `echo_sound.rs` and `word_match.rs`.
- **Why:** the echo rule compares words and times. The times of Whisper are often seconds wrong, so
  the rule removed nothing. When it fires, it can also remove a user who says the same words.
- **Patch:** compare the sound of the microphone line with the call side at one steady delay. The
  sound decides in both directions.
- **Workaround:** none. Margin pins a commit that has the patch.

## 42. Cut a repetition loop in the live transcript
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/live_transcript.rs`, `streaming_whisper.rs`, `crates/whisper-guard`.
- **Why:** the live path decodes one time and has no check for a loop. One word could fill the line.
- **Patch:** cut the loop to one copy. Decode a finished line once more when a language is set. Give
  a short piece of audio a limit of tokens.
- **Workaround:** none. Margin pins a commit that has the patch.

## 43. Do not name a meeting after a noise
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/pipeline.rs`.
- **Why:** the first line gives the title. With "(phone ringing)" as the first line, the meeting and
  a project got that name.
- **Patch:** a line that is only in round or square brackets gives no title and no project.
- **Workaround:** none. Margin pins a commit that has the patch.

## 44. Stop a silent recording also while a device is away
- **Status:** in Margin's pinned core. The part for a Windows call is sent as
  silverstein/minutes#1629. The sleep, the wait for a device on trial, and the other recordings are
  not sent yet.
- **Where:** `crates/core/src/capture.rs` (`RecordingSafetyGuard`), `microphone_recovery.rs`.
- **Why:** #37 left out the silence while a device is away. After a call with the headset switched
  off, the recording went on for up to 8 hours. A device that failed again and again also started the
  time again each time. On Windows the clock goes on during a sleep, and the sleep counted.
- **Patch:** the time goes on while a device is away. It starts again when a new device has worked for
  5 seconds, and the stop waits up to 10 seconds for a device on trial. A long time between two checks
  is a sleep and does not count. On Windows, while no microphone works, each sound of
  the call counts, because some drivers apply the volume before the recording.
- **Workaround:** none. Margin pins a commit that has the patch.

## 45. Windows: keep the call side at its place after a gap or a late output
- **Status:** merged in silverstein/minutes#1628, after v0.46.0.
- **Where:** `crates/core/src/wasapi_loopback/timeline.rs`.
- **Why:** a short gap cut up to some 100 ms off the sound after it, when the file was ahead of the
  clock. A Bluetooth output that wakes up late moved the call side for the rest of the recording.
- **Patch:** cut only what overlaps with written audio. A delay ends when the packets are on time for
  200 ms, or at the first one after a pause. Later pauses are made shorter until the file is on the
  clock again.
- **Workaround:** none. The commit that Margin pins has it.

## 46. Windows: keep the microphone at its place after a stall, a sleep or a slow start
- **Status:** the clock of the microphone is merged in silverstein/minutes#1628. The rest is sent as
  silverstein/minutes#1629, and in Margin's pinned core.
- **Where:** `crates/core/src/streaming.rs`, `microphone_clock.rs`, `microphone_recovery.rs`,
  `capture.rs`.
- **Why:** a stop within 400 ms after a stall lost the audio that waited for its place. A microphone
  that went on after a sleep was up to 1.5 s from the call side. One that needed more than 3 s to start
  was up to 50 ms away.
- **Patch:** write the waiting audio before a stop and before a change of the microphone. Open the
  microphone again after a sleep. Give a slow first microphone the clock of the call side.
- **Workaround:** none. Margin pins a commit that has the patch.

## 47. Windows: stop a recording that still waits for its microphone
- **Status:** merged in silverstein/minutes#1628, after v0.46.0.
- **Where:** `crates/core/src/capture.rs`.
- **Why:** a recording waits up to 3 s for the first audio of the microphone. Nobody read the file
  that `minutes stop` leaves in that time.
- **Patch:** the wait and the recording ask for a stop in the same way.
- **Workaround:** none. The commit that Margin pins has it.

## 48. Windows: record an output that opens slowly, and wait for one on one thread
- **Status:** sent as silverstein/minutes#1629, and in Margin's pinned core.
- **Where:** `crates/core/src/wasapi_loopback/recovery.rs`, `worker.rs`, `engine.rs`.
- **Why:** an output that needs two to four seconds to open was given up after two, again and again.
  With no device for calls, the recording started a new thread every 500 ms.
- **Patch:** the first slow attempt goes on while another output stands in. One thread waits for a
  device that is not there.
- **Workaround:** none. Margin pins a commit that has the patch.

## 49. Let only a real microphone stand in for a lost one
- **Status:** sent as silverstein/minutes#1629, and in Margin's pinned core.
- **Where:** `crates/core/src/capture.rs`.
- **Why:** a virtual cable could stand in, and then your side was recorded from a device that nobody
  speaks into. A check of the words "virtual" and "pulse" alone also refuses real headsets.
- **Patch:** ask for the category that the list of devices has, and look for the names of virtual
  cables.
- **Workaround:** none. Margin pins a commit that has the patch.

## 50. Ask less often for the devices, and log a device that is back as information
- **Status:** sent as silverstein/minutes#1629, and in Margin's pinned core.
- **Where:** `crates/core/src/microphone_recovery.rs`, `capture.rs`,
  `wasapi_loopback/notices.rs`.
- **Why:** a recording asked every 500 ms which microphone the system prefers, each time on a new
  thread. The lines "Your side is now recorded from" and "System audio capture now follows" had the
  level of a warning.
- **Patch:** ask for the microphone each two seconds. The two lines are information. Their steps and
  texts stay the same.
- **Workaround:** none. Margin pins a commit that has the patch.

## 51. Tell the host when a recording is about to stop by itself
- **Status:** not in Margin's pinned core, not sent.
- **Where:** `crates/core/src/capture.rs`, `send_desktop_notification` and the two recording loops.
- **Why:** core shows its safety messages with `osascript`, so only on macOS and under the name
  "Minutes". Elsewhere it prints them to stderr, and a window app has none. A host cannot say in its
  own words that a silent recording stops in one minute, or why one stopped.
- **Patch:** a callback or an event for `SafetyAction::Warning` and `SafetyAction::Stop` with the
  reason, and a way for the host to turn off the notifications of core.
- **Workaround:** `silencewatch.rs` hears the text of the warning through `tracing`, on Windows
  only (D142).

## 52. Let a call change its language
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/transcribe.rs` and `config.rs`.
- **Why:** with no language set, core keeps the first language that it detects for the whole meeting.
  A call in Hindi and English then loses one of them.
- **Patch:** a switch `transcription.lock_detected_language`. The default is on, as now.
- **Workaround:** none. Margin turns the switch off (D143).

## 53. Let a host turn off live names and the notice for a silent microphone
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/live_transcript.rs`, `mic_silence.rs` and `config.rs`.
- **Why:** a host can have its own live view and its own warning. Then core shows a name that nobody can
  correct, and a second notification under the name "Minutes".
  The notice also comes too early. While core looks for a lost microphone, its side has silence, and
  the notice counts that as a microphone that hears nothing. The person already got a message
  about the lost device. The time of a recovery must not count.
- **Patch:** the switches `voice.live_names` and `recording.mic_silence_notice`. The default is on.
- **Workaround:** none. Margin turns both off (D143).

## 54. Do not transcribe a whole side of a call because nobody speaks in it
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/transcribe.rs` and `transcript_checkpoint.rs`.
- **Why:** when Silero finds no speech, or one piece of speech, core gives the whole file to Whisper. On the
  side of a person who only listens, Whisper then writes sentences that nobody said, and it needs
  minutes for it.
- **Patch:** for a separate side that Silero planned, no speech is an empty side, after the second try with
  the low threshold. One piece of speech is transcribed alone. Nothing changes for a recording with one
  file, or when core plans from the level of the sound.
- **Workaround:** none. Margin pins a commit that has the patch.

## 55. Let a host keep the name that somebody said
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/pipeline.rs`, `config.rs`.
- **Why:** after "This is Ana", core writes the name of the user when the two sound alike. In a meeting, the
  speaker can be another person with a similar name. Nobody sees that the text was changed.
- **Patch:** a switch `transcription.correct_own_name`. The default is on, as now.
- **Workaround:** none. Margin turns the switch off (D143).

## 56. Read the audio of a side through a buffer
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/diarize.rs`, `load_wav_audio` and the two probes of a stem.
- **Why:** `hound` asks its reader for one sample at a time. An open file without a buffer then costs one
  system call for each sample. On Windows this took 150 to 440 s for a call of 85 minutes.
- **Patch:** a `BufReader` around the file. The labels are the same, and the read takes 2 s.
- **Workaround:** none. Margin pins a commit that has the patch.

## 57. Keep UNKNOWN in the speakers of a call
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/diarize.rs`, `remap_diarization_labels`.
- **Why:** when the engine cannot tell a voice, it says UNKNOWN. In a call, core gave it a number like a person.
- **Patch:** UNKNOWN keeps its name, and it does not count as a speaker.
- **Workaround:** none. Margin pins a commit that has the patch.

## 58. Give a line of a call the voice that covers most of it
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/source_transcript.rs`, `apply_speakers`.
- **Why:** one voice had to cover the whole line within half a second. The turns have gaps for breaths, so
  two of three lines of a real call had no speaker.
- **Patch:** the voice with the largest overlap, with two limits (D147).
- **Workaround:** none. Margin pins a commit that has the patch.

## 59. Keep the main speakers when there are more than 64 groups
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/diarize_legacy.rs`, `diarize_tracks.rs`.
- **Why:** the 65th group ended the whole step with an error, and nobody got a label.
- **Patch:** the groups with the least speech are left out, and their turns are UNKNOWN.
- **Workaround:** none. Margin pins a commit that has the patch.

## 60. Give the last word of a sentence back to its speaker
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/diarize.rs`, `smooth_segment_boundary_runs`.
- **Why:** Whisper often puts the last word of a sentence into the pause before the next turn. The next
  speaker then gets it: "We expect about 60" and "visitors.".
- **Patch:** a word that ends an open sentence and lies in no turn goes back to the run before it. A real
  short answer has a turn of its own, so "Yes." stays a turn. The rule is the same for every script.
- **Workaround:** none. Margin pins a commit that has the patch.

## 61. Do not look for speakers on the user's side without a saved voice of the user
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/pipeline.rs`, `single_stem_speaker_self_attribution`.
- **Why:** this second run takes as long as the first one. It only decides if a saved voice confirms the name
  of the user.
- **Patch:** no run when there is no saved voice of the user, or when voice matching is off. The name and its
  confidence stay the same.
- **Workaround:** none. Margin pins a commit that has the patch.

## 62. Join the lines of one sentence in a call
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/source_transcript.rs`, `apply_speakers`.
- **Why:** some Whisper models cut a sentence into lines of a few words. Each one gets its own label and time,
  so the transcript is hard to read.
- **Patch:** lines of the same speaker and the same side join until a sentence ends, with a limit of 30 words,
  20 seconds, and a pause of 0.3 seconds. Lines without a speaker do not join.
- **Workaround:** none. Margin pins a commit that has the patch.

## 63. Count only time awake in the stall limit of a Whisper pass
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/transcribe.rs`, `WhisperWatchdog`.
- **Why:** the limit of 20 minutes without progress uses `Instant`. On Windows, `Instant` counts the time that the
  computer sleeps. A laptop that slept longer lost the whole pass when it woke up. The error text for a stall was
  also never used: it asks for the word "abort" in the error of whisper-rs, which gives only a number.
- **Patch:** a pause between two calls of the abort callback counts for at most 10 seconds. The watchdog remembers
  that it stopped the pass, and the error then says so.
- **Workaround:** none. Margin pins a commit that has the patch.
