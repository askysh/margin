# Upstream patches (candidates for PRs to silverstein/minutes)

Each entry: what, why, where. Upstream shipped #11 (transcript checkpoints) in v0.33.0.
It shipped part of #12 and part of #16 in v0.34.0. We work around the others locally. A check of #1, #6, #9, #13, #15 and #17 against v0.34.2
found no change. Margin did not check the rest. #26, #27, #29 and #37 to #50 are in the core that Margin pins
now (DECISIONS.md D104). Line numbers are for the commit that the entry
It shipped part of #12 and part of #16 in v0.34.0. We work around #1–#24 locally. #52
onward are commits in Margin's vendored core, `vendor/minutes-core`, at v0.34.2 (DECISIONS.md
D80). Each one is written to be sent upstream as a pull request, and each defaults to
upstream's behaviour. A check of #1, #6, #9, #13, #15 and #17 against v0.34.2
found no change. Margin did not check the rest. Line numbers are for the commit that the entry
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
- **Also:** send `"keep_alive"` from a new `summarization.ollama_keep_alive` key. Without it,
  Ollama unloads the model 5 minutes after a call, and the next meeting's summary waits for
  the load. Core's own prewarm (`ollama.rs`) sends `"10m"`, but the summary calls send
  nothing.
- **Also:** send `options.num_ctx` big enough for a chunk. Core's 4000-token chunks are
  counted at 4 characters per token, but a labelled transcript runs about 2.9, so a chunk
  is about 5500 tokens and Ollama's default 4096 window cuts it without an error (D217).
  Until core does, Margin's forwarder sends 8192, or more when the part needs it (D225).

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
  `DecodePlan` cuts and no longer copies the chunker (DECISIONS.md D102). Still missing:
  `transcribe::meeting_group_target` is `pub(crate)`, so `piece_cut::group_target` copies it
  (for the engine whisper, `WHISPER_GROUP_TARGET_SAMPLES`). A test reads core's source and
  fails when it changes. The patch that is left: make `meeting_group_target` public.
- **Workaround:** `src-tauri/src/piece_cut.rs` asks `DecodePlan` for the cuts and copies the
  group target.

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
- **Status:** in Margin's pinned core, not sent yet. Upstream gave issue 253 to Margin's
  owner.
- **Where:** a new module `crates/core/src/wasapi_loopback/`, and the backend
  `wasapi-loopback` in `system_audio_backend.rs` and `capture.rs`.
- **Why:** core records the other people on a call on macOS only. On Windows a user must
  install a virtual cable.
- **Patch:** WASAPI loopback as a call source. It follows the default output and the output
  for calls, fills idle time with silence, and opens the stream again when a device goes.
- **Workaround:** none. Margin pins a commit that has the patch.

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
- **Status:** in Margin's pinned core, not sent yet.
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
- **Status:** in Margin's pinned core, not sent yet.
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
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/wasapi_loopback/timeline.rs`.
- **Why:** a short gap cut up to some 100 ms off the sound after it, when the file was ahead of the
  clock. A Bluetooth output that wakes up late moved the call side for the rest of the recording.
- **Patch:** cut only what overlaps with written audio. A delay ends when the packets are on time for
  200 ms, or at the first one after a pause. Later pauses are made shorter until the file is on the
  clock again.
- **Workaround:** none. Margin pins a commit that has the patch.

## 46. Windows: keep the microphone at its place after a stall, a sleep or a slow start
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/streaming.rs`, `microphone_clock.rs`, `microphone_recovery.rs`,
  `capture.rs`.
- **Why:** a stop within 400 ms after a stall lost the audio that waited for its place. A microphone
  that went on after a sleep was up to 1.5 s from the call side. One that needed more than 3 s to start
  was up to 50 ms away.
- **Patch:** write the waiting audio before a stop and before a change of the microphone. Open the
  microphone again after a sleep. Give a slow first microphone the clock of the call side.
- **Workaround:** none. Margin pins a commit that has the patch.

## 47. Windows: stop a recording that still waits for its microphone
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/capture.rs`.
- **Why:** a recording waits up to 3 s for the first audio of the microphone. Nobody read the file
  that `minutes stop` leaves in that time.
- **Patch:** the wait and the recording ask for a stop in the same way.
- **Workaround:** none. Margin pins a commit that has the patch.

## 48. Windows: record an output that opens slowly, and wait for one on one thread
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/wasapi_loopback/recovery.rs`, `worker.rs`, `engine.rs`.
- **Why:** an output that needs two to four seconds to open was given up after two, again and again.
  With no device for calls, the recording started a new thread every 500 ms.
- **Patch:** the first slow attempt goes on while another output stands in. One thread waits for a
  device that is not there.
- **Workaround:** none. Margin pins a commit that has the patch.

## 49. Let only a real microphone stand in for a lost one
- **Status:** in Margin's pinned core, not sent yet.
- **Where:** `crates/core/src/capture.rs`.
- **Why:** a virtual cable could stand in, and then your side was recorded from a device that nobody
  speaks into. A check of the words "virtual" and "pulse" alone also refuses real headsets.
- **Patch:** ask for the category that the list of devices has, and look for the names of virtual
  cables.
- **Workaround:** none. Margin pins a commit that has the patch.

## 50. Ask less often for the devices, and log a device that is back as information
- **Status:** in Margin's pinned core, not sent yet.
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

## 52. VAD and decoding settings for the batch whisper pass
- **In Margin's vendored core** (v0.34.2, DECISIONS.md D80). Applied without changes.
- **Where:** `crates/core/src/config.rs` `TranscriptionConfig`. `transcribe.rs`
  `transcribe_with_whisper` (new `apply_whisper_tuning`, `configured_vad_params`).
- **Why:** `whisper_guard::default_whisper_params` always uses whisper.cpp's Silero
  defaults (threshold 0.5, 250 ms shortest speech, 30 ms padding) and whisper.cpp's text
  conditioning. On AMI, 77% of Margin's word errors are deletions, mostly short
  backchannels that the VAD drops. Hosts cannot tune any of it.
- **Patch:** optional `transcription.vad_threshold`, `vad_min_speech_ms`,
  `vad_min_silence_ms`, `vad_speech_pad_ms` and `n_max_text_ctx`, plus `suppress_nst`
  (default false). A missing key keeps whisper.cpp's value, so existing configs decode
  exactly as before. The fields are part of `TranscriptionConfig`'s `Debug` output, so
  transcript checkpoints made with other values are not reused.
- **Caveat for the PR:** whisper.cpp passes the initial prompt through the same buffer as
  the earlier text. `n_max_text_ctx = 0` therefore also drops the vocabulary prompt. The
  doc comment says so.
- **Tests:** `transcribe::tests::vad_tuning_is_absent_by_default_and_follows_the_config`.

## 53. An opt-in bare-term vocabulary prompt (measured worse, off by default)
- **In Margin's vendored core** (v0.34.2). Applied without changes. On the old branch the
  bare list was first the default and then became opt-in. Here it is one commit.
- **Where:** `crates/core/src/transcribe.rs` `DecodeHints::whisper_terms_prompt` and
  `transcribe_with_whisper`. `config.rs` `transcription.prompt_terms_only`.
- **Why:** Whisper's prompt is earlier transcript text that conditions spelling and style.
  It does not follow the instruction in "Names and terms that may appear in this audio: …
  Preserve spelling exactly when heard.", and reads that sentence back on noise.
- **Measured (AMI, large-v3-turbo):** the bare list raised WER from 26.6% to 30.3% on
  ES2004a (insertions 33 → 89) and from 26.2% to 26.7% on TS3003a. An unpunctuated list
  conditions unpunctuated, fragmented output and repeated phrases. So the sentence stays
  the default, and `prompt_terms_only = true` is only for experiments.
- **Tests:** `transcribe::tests::decode_hints_build_whisper_prompt` checks both prompts.

## 54. A speaker-count range for diarization, and a cap from the calendar
- **In Margin's vendored core** (v0.34.2). Applied without changes.
- **Where:** `crates/core/src/config.rs` `DiarizationConfig`. `diarize_tracks.rs`
  `cluster_embeddings` (`SpeakerBounds`). `diarize_legacy.rs` (`cap_template_clusters`).
  `pipeline.rs` (`config_with_attendee_speaker_cap`, at both diarization call sites).
- **Why:** clustering stops at a fixed cosine threshold and knows nothing about how many
  people were there. On AMI ES2004a, community-1 found 5 speakers for 4 people. The
  matched calendar event already tells core who was invited.
- **Patch:** `diarization.max_speakers` and `min_speakers` (both optional) and
  `max_speakers_from_attendees` (default false).
  - community-1: the agglomeration stops above the threshold once at the minimum. Above
    the maximum after the threshold pass, it queues the remaining clusters' compatible
    pairs (k²/2 for k clusters, never one per observation pair) and keeps merging. When
    only same-window pairs are left, the closest clusters merge anyway, because the count
    was asked for.
  - legacy: the closest template clusters merge down to the maximum.
  - With `max_speakers_from_attendees`, the cap is the attendees plus one, or
    `max_speakers` if that is smaller. The count comes from the job's calendar event when
    it has one, else from the attendee list saved with the transcript, with combined
    entries ("Gert and Liam", "Bo & Cy") split.
- **Tests:** `diarize_tracks::tests::a_maximum_*`, `a_minimum_stops_merging_above_the_threshold`,
  `diarize_legacy::tests::template_clusters_merge_closest_first_down_to_the_cap`,
  `pipeline::tests::the_attendee_cap_is_attendees_plus_one_and_never_raises_max_speakers`.

## 55. Give short community-1 tracks a speaker instead of `UNKNOWN`
- **In Margin's vendored core** (v0.34.2). Applied without changes. The diarize files are
  the same at the old pin and at v0.34.2.
- **Where:** `crates/core/src/diarize.rs` `diarize_with_pyannote_rs`. `diarize_tracks.rs`
  `attach_short_tracks`. `config.rs` `diarization.attach_unknown`.
- **Why:** a local track with under 1.5 s of clean audio is not clustered and is labelled
  `UNKNOWN`. That covers most backchannels: 64 `UNKNOWN` lines in Margin's ES2004a
  transcript.
- **Patch:** with `attach_unknown` (default false), such a track takes:
  1. the speaker of the nearest clustered speech on both sides, when it is the same
     speaker and each side is within 1 s
  2. else the nearest cluster to an embedding of its own clean audio (when it has at least
     0.5 s), if the similarity is above the clustering threshold
  3. else it stays `UNKNOWN`.

  It never takes a speaker that another clustered track of the same window has, since
  the segmentation model separated them. An attached track is recorded as speech of its
  label with no embedded audio. When a label's attached speech is more than 10% of its
  speech, it is reported as uncovered, so voice matching's coverage guard
  (`diarize::segment_covers_its_speech`) does not auto-name that label. The default path
  keeps upstream's strict guard. A short track whose embedding comes back invalid is
  skipped, not an error.
- **Tests:** `diarize_tracks::tests::a_short_track_*` (3 tests).

## 56. Write the raw diarization as RTTM
- **In Margin's vendored core** (v0.34.2). Applied without changes.
- **Where:** `crates/core/src/diarize.rs` (`segments_to_rttm`, `write_meeting_rttm`).
  `pipeline.rs`, next to the meeting embeddings sidecar, after any title rename.
  `config.rs` `diarization.write_rttm`.
- **Why:** transcript lines are a poor stand-in for speaker turns: no overlap, and a line
  runs until the next one. Scoring tools (pyannote.metrics, dscore, md-eval) read RTTM.
- **Patch:** with `write_rttm` (default false), `<meeting>.diarization.rttm` sits beside
  the meeting `.md`, one `SPEAKER <file> 1 <start> <dur> <NA> <NA> <spk> <NA> <NA>` line
  per segment. The first line is the comment `;; written by Margin`. Core replaces only a
  regular file (not a symlink) that starts with that line. It writes a 0600 temp file and
  renames it into place. The temp name is unique per write (`<target>.<pid>-<n>.tmp`), and
  only files of exactly that shape left more than a minute ago are cleaned up. The marker
  check reads 64 bytes. A foreign file is logged and left alone. The name is core's own,
  so a user's `<meeting>.rttm` is never touched.
- **Tests:** `diarize::tests::rttm_has_one_speaker_line_per_segment_and_skips_empty_ones`,
  `the_rttm_has_its_own_private_name_beside_the_meeting`.

## 57. A fuller community-1 pipeline: overlapping windows and frame aggregation
- **In Margin's vendored core** (v0.34.2). Applied without changes.
- **Where:** `crates/core/src/diarize.rs` (`segmentation_classes`, `diarize_community_full`).
  `diarize_tracks.rs` (`decode_window_slots`, `aggregate_windows`). `config.rs`
  `diarization.speaker_pipeline`.
- **Why:** core's community-1 path uses non-overlapping 10 s windows and labels each local
  track on its own. pyannote's pipeline slides the window, clusters every window's local
  speakers, and decides each frame from all the windows that cover it.
- **Patch:** `speaker_pipeline = "full"` (default `"simplified"`):
  - a 10 s window every 2.5 s, longer steps when needed to stay within clustering's
    observation budget
  - an embedding per local speaker with at least 1 s of clean audio
  - the existing centroid agglomeration, with the configured threshold and bounds
  - per frame, the speaker count is the rounded mean count of active local speakers over
    the covering windows, and the frame goes to that many speakers with the most votes.

  No VBx: it needs PLDA parameters that the ONNX model set does not include. The value is
  read without regard to case. An unknown value is logged and means "simplified". Each
  observation reports its whole track as speech. Aggregated speech that no observed track
  covers, compared on the same frame grid, is reported as uncovered, so the voice-matching
  coverage guard holds and a fully embedded speaker can still be named.
- **Tests:** `diarize_tracks::tests::decoding_keeps_each_tracks_local_slot`,
  `aggregation_votes_across_overlapping_windows_and_keeps_overlap`.

## 58. The summary prompt forbids a lead-in and a closing offer
- **In Margin's vendored core** (v0.34.2). Adapted: v0.34.2 builds every summary system
  prompt in `build_system_prompt_for_config`, which also adds the recorder block. The
  switch goes through that function instead of each engine's call.
- **Where:** `crates/core/src/summarize.rs` `build_system_prompt_for_config`,
  `build_base_system_prompt`. `config.rs` `summarization.no_lead_in`.
- **Why:** small local models (qwen3.5:4b) open with "Based on the transcript provided,
  here is a structured summary…" and close with "Let me know if…". Those lines land in the
  meeting note.
- **Patch:** `summarization.no_lead_in` (default false: upstream's prompt). When it is on,
  one paragraph goes before the format block: start with the TITLE line, end with the last
  section, nothing before or after. Margin also strips such lines afterwards (D94).
- **Tests:** `summarize::tests::the_system_prompt_forbids_a_lead_in_and_a_closing_offer`.

## 59. A model that is not one of ggerganov's files
- **Not patched.** A workaround entry. The code is the same at v0.34.2.
- **Where:** `crates/core/src/health.rs` and `transcribe.rs` resolve
  `model_path/ggml-{model}.bin`. The CLI's setup downloads only from
  `huggingface.co/ggerganov/whisper.cpp`.
- **Why:** fine-tuned whisper models, such as Trelis/whisper-hinglish-preview converted to
  ggml, load in stock whisper.cpp. A host can offer one only by naming the file
  `ggml-<id>.bin` and handling the download itself.
- **Patch:** an optional `transcription.model_file` (a path), used instead of the derived
  name when set, and a `ModelSpec` with a URL and checksum in the download API from #2.
- **Workaround:** pull request 25's "hinglish" model id expects `ggml-hinglish.bin` in the
  models folder and offers no download. It is not on this branch yet.

## 60. Fallback models for a missing model file
- **In Margin's vendored core** (v0.34.2). Adapted: v0.34.2 has no per-chunk whisper loop.
  `MeetingGroupDecoder` loads the model once per meeting, so it keeps the fallback's
  config, decodes every group with it, and puts the fallback record on the lines it
  returns. v0.34.2 already writes processing warnings at the transcript write (for
  Sherpa's engine fallback) and copies them into the summarized file, so the model
  fallback joins that list.
- **Where:** `crates/core/src/transcribe.rs` `load_whisper_context`, `MeetingGroupDecoder`,
  `ModelFallback`, `FilterStats::model_fallback`. `config.rs`
  `transcription.missing_model_fallbacks`, `missing_model_fallback_language`,
  `TranscriptionConfig::language_for`, `Config::live_language`, `Config::dictation_language`.
  `pipeline.rs` (both writers of `processing_warnings`). `live_transcript.rs`,
  `apple_speech_shadow.rs`. `process_trace.rs` `update_language`. `dictation.rs`.
  `source_transcript.rs` (merges the record of both tracks). `summarize.rs`
  `config_for_transcript`. `resummarize.rs`.
- **Why:** a host that offers a model it cannot download (#59) needs the meeting
  transcribed anyway when the file goes missing, without rewriting the user's choice.
- **Patch:** `missing_model_fallbacks: Vec<String>` (default empty, which keeps upstream's
  error). When `model`'s file is missing, empty or fails to load, the next entry that
  loads is used, with a warning.
  - **Language.** With fallbacks set, `language` belongs to `model` alone. Every other
    model runs with `missing_model_fallback_language` (default `None`: detect): a
    fallback, the live transcript's model, whatever the live backend, and dictation. The
    process trace records the fallback's language. With no fallbacks, every reader gets
    `language`, as upstream.
  - **Record.** The meeting file gets a processing warning `{step: transcribe, reason:
    model_fallback, message: "used <model> because <model> missing|empty|failed to
    load"}`, and `status: degraded`. `ModelFallback::from_warning` and `recorded_in` read
    it back, so a host need not parse the message.
  - **Summary and title.** After a fallback the transcript is in the fallback's language,
    so `summarize::config_for_transcript` gives the summary and the LLM title
    `language_for(<model that ran>)`, in both pipeline paths and in `resummarize_meeting`.
    Without a fallback the config is passed through unchanged.
  - **Gap.** A rolling checkpoint span does not carry the record. A meeting that is built
    only from accepted spans has no `model_fallback` warning, although each span decoded
    with the fallback's model and language.
- **Tests:** `transcribe::tests::missing_empty_or_broken_models_fall_back_with_the_fallback_language`,
  `the_process_trace_records_the_fallback_language`, `a_model_fallback_warning_reads_back`,
  `chunk_stats_keep_the_model_fallback`,
  `pipeline::tests::the_meeting_file_records_which_fallback_model_transcribed`,
  `the_llm_title_follows_the_language_of_the_model_that_transcribed`,
  `summarize::tests::an_auto_summary_follows_the_language_of_the_model_that_transcribed`,
  `resummarize::tests::after_a_model_fallback_the_summary_language_follows_the_fallback`,
  `config::*::dictation_gets_the_language_only_when_it_runs_the_configured_model`,
  `without_fallbacks_every_model_and_the_live_transcript_keep_the_language`,
  `with_fallbacks_only_the_configured_model_gets_the_language`,
  `live_transcript::tests::the_live_transcript_beside_a_hinglish_model_uses_the_fallback_language`.
  The tests that load a model need `MINUTES_TEST_WHISPER_MODEL`, the path of a real ggml
  model, and return early without it.

## 61. Meeting chunks: a speech threshold and padding
- **In Margin's vendored core** (v0.34.2). Rebuilt: from v0.34 the chunker feeds
  `DecodePlan`, the decode groups and the cuts between them, for the whole-file pass,
  checkpoint spans and the recording-time cutter. The settings now reach every plan.
- **Where:** `crates/core/src/transcribe.rs` `MeetingChunking`, `detect_meeting_vad_chunks`,
  `pad_meeting_chunks`. `decode_groups.rs` `DecodePlan::for_source`,
  `for_growing_source`, `chunker_reset_after`. `capture_checkpoint.rs` (`feed`,
  `span_cut`). `transcript_checkpoint.rs` (`SpanTranscriber`, `SourcePass`). `config.rs`
  `transcription.meeting_chunk_noise_multiplier`, `meeting_chunk_pad_ms`.
- **Why:** before whisper runs, the energy chunker decides which audio of a meeting is
  transcribed at all. A 100 ms window counts as speech only above 4× the adaptive noise
  floor. The gaps between chunks are dropped, and a chunk starts exactly at its first loud
  window. On AMI, 5.9% (ES2004a) and 15.8% (TS3003a) of the reference speech lies outside
  the chunks, so no decoder or Silero setting can recover it.
- **Patch:** `meeting_chunk_noise_multiplier` (default 4.0, a value that is not finite and
  positive means 4.0) and `meeting_chunk_pad_ms` (default 0).
  - With a pad, each chunk grows by that much on both sides, within the audio. Chunks that
    then overlap are merged, so no sample is transcribed twice. A merge that would pass the
    45 s chunk limit meets halfway between the two chunks instead. A padded chunk can pass
    45 s by up to twice the pad.
  - `MeetingChunking::from_config` is public, and `DecodePlan::for_source` and
    `for_growing_source` take it. Every plan of a meeting must use the same value. The
    plan keeps it, so `matches_span` checks a span with the same chunking.
  - A cut after a padded chunk is the pad closer to the chunk's end, never before it. That
    is where the unpadded chunker resets. A span that starts there gets the whole-source
    chunks when the pause before the next chunk is at least 0.8 s plus the pad. After a
    shorter pause the final pass finds other groups at that edge, rejects the span, and
    decodes that range again. Padding is clamped to the audio a span holds, so it never
    reads across a span edge.
  - The defaults give upstream's chunks, groups and cuts exactly. Both fields are in
    `TranscriptionConfig`'s `Debug` output, which the checkpoint fingerprint hashes, so
    spans made with other values are not reused.
- **Tests:** `transcribe::tests::default_meeting_chunking_is_upstreams`,
  `padded_meeting_chunks_widen_clamp_and_merge`,
  `padded_chunks_never_overlap_and_keep_the_45_second_limit`,
  `a_lower_noise_multiplier_keeps_quieter_speech`,
  `decode_groups::tests::with_padded_chunks_a_span_between_cuts_still_matches`.

## 62. The full speaker pipeline falls back on very long recordings
- **In Margin's vendored core** (v0.34.2). Applied without changes.
- `speaker_pipeline = "full"` lengthens its window step so three local speakers per window
  fit clustering's observation budget. Past about two hours the step would exceed the 10 s
  window and leave audio between windows unsegmented, so such a recording takes the
  simplified path, with a warning in the log (`diarize.rs` `full_pipeline_fits`). Also in
  this commit: #61's doc says a padded chunk may pass 45 s by up to twice the padding, and
  its test asserts that bound. The `write_rttm` doc names the real file,
  `<meeting>.diarization.rttm`.

## 63. Hold: the capture keeps its streams open and writes nothing
- **In Margin's vendored core** (v0.34.2). Margin-only: upstream has no hold.
- **Where:** `crates/core/src/capture.rs` `set_capture_held`, `capture_held`,
  `safety_check_for_turn`, `CaptureWriterPump::start` (a `held` function), `flush_through`
  (a `held` flag), `record_to_wav_with_lifecycle` (clears the flag at start).
- **What:** while held, the single-source pump drains and drops its samples, and the
  dual-source mixer skips `write_slot` for both stems, so they stay aligned. The safety
  guard counts no silence and no call-ended time while held, and still checks the time and
  disk limits. The level reads 0.
- **Dual source:** a slot is held when either source delivers it while held
  (`DualSourceSlots::held_slots`), not when it is written. A slot waits for both sources,
  and can wait seconds when one source lags, so the state at write time would record held
  audio after Resume. A slot that neither source delivered follows the state at write time.
  On the fork's mixer (`d5d083e`) a slot that waited by time, not for a source, also follows
  the state when it is placed, so the held edge there is approximate.
- **Why:** D205. The recording skips the held span, so the duration, rolling transcription
  and the final pass agree with no change to them.
- **Tests:** `capture::tests::a_held_capture_writes_no_slots_and_keeps_the_stems_aligned`,
  `a_hold_follows_arrival_when_the_voice_source_lags`,
  `the_writer_pump_writes_nothing_while_held`, `a_held_turn_counts_no_silence`.

## 64. A voice watchdog restarts a stalled or zeroed mic (dropped)
- Dropped on 2026-12-27, when Margin moved to the minutes fork at `d5d083e`. That core
  brings its own microphone recovery (`MicrophoneRecovery`), so `VoiceWatchdog` and
  `request_source_restart` are gone, and so is the app's D209 restart on a silent
  microphone. The number stays so later references hold.

## 65. A review list for knowledge facts, and person merges on request
- **In Margin's vendored core** (v0.34.2). New module `knowledge_review.rs`, a
  `knowledge.review` key (default `false`) and one call in `knowledge.rs`
  `write_authorized_meeting`.
- **Why:** a fact below `knowledge.min_confidence` (a person only mentioned, for example)
  is counted in `facts_skipped` and then lost. A host has no way to let a person confirm
  it. `entity_cluster` can tell that two names may be one person, but it is
  `pub(crate)` and nothing can act on it.
- **Patch:** with `knowledge.review = true`, each fact below the threshold is kept in
  `<minutes_dir>/knowledge-review.json` (file-locked, written by rename). `pending`,
  `decide` (accept with text, or reject) and `merge_people` are public. A decision and a
  merge take effect through `refresh_after_source_change`, so the normal authorized write
  retracts and rewrites the meeting's derivatives. An accepted fact is written at
  `Explicit`. `suggest_person_merges` wraps the clustering and never merges. With the key
  off, nothing is stored and the write is as upstream.
- **Stale items:** a fact's id holds its text, and the text can hold the meeting title, so
  a renamed or edited meeting no longer makes the fact. `decide` first re-extracts the
  meeting's facts (`knowledge::current_facts_for_review`, the same extraction and source
  key as the authorized write) and refuses a decision on an id that no current fact has.
  It removes that item, so a decision is never stored without taking effect.
- **Tests:** `knowledge_review::tests`, including an end-to-end ingest, accept and merge
  through the wiki adapter.

## 66. A summary request for Ollama has its own time limit, and a lost chunk is asked for again
- **In Margin's vendored core** (v0.34.2). `config.rs` `SummarizationConfig::ollama_timeout_secs`
  (default `120`, the old fixed limit) and `summarize.rs` `summarize_with_ollama`
  (`http_post_within`, `with_retries`).
- **Why:** core sends each chunk of a long transcript as one non-streaming request with a
  fixed 120 s limit, and one failed chunk drops the whole summary. A local model writes a
  chunk's summary at about 12 tokens per second, so one chunk took 67 to 71 s with nothing
  else running (6000 and 16000 characters: 67 s and 71 s, so the time is the summary being
  written, not the transcript being read) and passed 120 s when the model was shared.
  Margin recorded 66 Ollama summaries from 24 Nov to 19 Dec, and 9 finished. A meeting of
  an hour has about 6 chunks.
- **Patch:** the Ollama request uses `ollama_timeout_secs` (at least 10), and a chunk that
  fails with a lost connection or a 5xx is asked for once more, 3 s later, before the
  summary fails. A timeout, a refusal (4xx) and a 504 are not asked again, because the same
  part fails the same way (D225). With the default, a first try behaves as upstream.
- **Margin:** `corecfg` pins `ollama_timeout_secs` to at least 600 and the forwarder
  (`ollama_proxy.rs`) gives up 5 s before core does.
- **Tests:** `summarize::tests::with_retries_asks_again_and_stops_at_the_limit` and
  `an_ollama_chunk_that_fails_once_is_asked_again` (a local server that answers 500 once).

## 67. Calendar "access not granted" warning at most once an hour

- **File:** `crates/core/src/calendar.rs`.
- **Why:** the reminder poll runs every 30 s, and the helper's "access not granted" answer
  logged a warning each time: 12,428 lines of about 13,000 warnings in Margin's log, 6 Nov
  to 20 Dec, with Calendars access off.
- **Patch:** the warning repeats at most once an hour (`warn_access_not_granted`); in between
  it is logged at debug. Behaviour is unchanged (an empty list, no second prompt).
- **Test:** `calendar::access_warning_tests::the_access_warning_repeats_at_most_once_an_hour`.

## 68. A changed meeting is read into the knowledge base again
- **File:** `crates/core/src/knowledge.rs`.
- **Why:** each update of the knowledge base starts with a reconcile step. That step retires the
  facts of every source whose bytes changed, and the update then reads only its own meeting. So
  after an edit of one meeting, an update for another meeting or a merge of two people deleted the
  facts of the edited one. Nothing read it again.
- **Patch:** each step that takes a source out of the manifest writes its key into a new list
  `retired` there, in the same save. `ingest_file`, `update_from_meeting` and
  `refresh_after_source_change` read the sources of that list again after the update, under the
  same lock and with the same authorization. A source leaves the list when it is recorded again,
  and also when it is restricted or deleted: then it stays out, as before. One that cannot be read
  or is malformed at that moment stays in the list, and the next update tries again. A source that
  was never in the manifest is not added. An old manifest has no list and loads as before.
  `reconcile_knowledge_derivatives` still only retires. Margin does not call it.
  `calendar::percent_decode` is `pub(crate)` now, to get the path from a key.
- **Tests:** `a_source_that_could_not_be_read_comes_back_and_a_restricted_one_does_not`.
- **Margin:** `an_edited_meeting_keeps_its_facts_in_the_wiki` and
  `a_new_meeting_leaves_the_facts_of_an_edited_one_in_the_wiki` in `src-tauri/tests/wall.rs`.
