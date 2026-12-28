| Model | `--cpu` build | Vulkan, RTX 3070 Ti || `vulkan-1.dll`, with `VulkanRT-License.txt` | the Vulkan runtime files from LunarG, `<VULKAN_SDK>\runtime` | The Store build imports the Vulkan loader. A PC has it only when a graphics driver installed it. Not in a `--cpu` build. |
# Development

How to build Margin from source, run it, test it and move it to a new minutes-core. For
releases, see [releasing.md](releasing.md).

## Requirements

The app is for macOS. The Windows build has its own section below, [Windows](#windows).

- An Apple Silicon Mac with macOS 14.4 or later.
- Xcode 26 or later, for `swiftc` and the macOS 26 Speech APIs that minutes-core uses.
  `build.rs` also compiles `src-tauri/speech/margin-speech.swift`, the Apple Speech live
  transcript helper, into `src-tauri/binaries/` (D56).
- cmake, bun and Rust from rustup.

```bash
brew install cmake
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
export PATH="$HOME/.cargo/bin:$PATH"
bun install
```

### The CXXFLAGS note

On macOS 26 and later, cargo cannot find the C++ standard library headers for
whisper.cpp. Set these two variables in every shell that runs cargo or `bunx tauri`:

```bash
export CXXFLAGS="-I$(xcrun --show-sdk-path)/usr/include/c++/v1" MACOSX_DEPLOYMENT_TARGET=14.4
```

`scripts/build-app.sh` and `scripts/release.sh` set them for you.

## Build the app

```bash
scripts/build-app.sh              # → src-tauri/target/release/bundle/macos/Margin.app
open src-tauri/target/release/bundle/macos/Margin.app
```

A cold build takes about 2 minutes for debug on an M-series Mac. A release build takes
longer, because the release profile uses whole-program LTO (DECISIONS.md D36). The app is
35 MB.

`scripts/build-app.sh` does not sign the app with a stable identity. macOS treats each new
build as a new app, so it asks for the Microphone and System Audio permissions again
after each rebuild. To keep the permissions, sign your builds with one identity (a
self-signed one is enough), or use [releasing.md](releasing.md) with `--sign-only`.

## Run in development

```bash
bunx tauri dev                    # hot-reloading UI, debug Rust
```

The UI is React and TypeScript in `src/`, built by Vite. The backend is Rust in
`src-tauri/src/`. It calls minutes-core in-process ([research.md](research.md) §2).

## Tests

```bash
(cd src-tauri && cargo test)      # Rust unit tests and the Claude wall
bun test                          # UI unit tests (src/*.test.ts)
bunx tsc --noEmit                 # UI type check (CI runs this and `bun run build`)
```

The UI tests use bun's own test runner. `tsconfig.json` leaves them out of the type
check, because `bun:test` has no types in this repository.

CI (`.github/workflows/ci.yml`) type-checks and builds the UI on each push and pull
request. The Rust side needs a macOS runner and a long build, so CI does not build it.
Run the Rust tests and the end-to-end pass locally.

### The end-to-end pass

`scripts/e2e/run.mjs` is a QA pass that acts as a user:

- It runs the built UI in headless WebKit. Each click goes to the real backend through
  `margin --dev serve`. This is a localhost bridge in front of the same functions the app
  calls.
- It uses a sandbox `HOME` and `MARGIN_HOME`. Your settings, meetings and voices are never
  touched.
- The bridge refuses permission requests, so no macOS prompt can appear. It also refuses
  to add the calendars of the Mac, and the pass checks that.
- On macOS the pass runs a copy of `debug/margin` in `$E2E_DIR/bin/`. It puts a fake
  `calendar-events` beside the copy. Core looks for the helper beside the running binary
  first, so the real helper, which reads your calendar, never runs. The fake logs its
  arguments to `$E2E_DIR/calendar-helper.log`. The calendar is off in the pass, so a check
  asserts that the log is empty at the end.
- In debug builds, `--simulate` plays a WAV in place of the microphone. It also plays
  `<wav>.voice.wav`, `<wav>.system.wav` and `<wav>.live.jsonl` when they exist. So the whole
  flow (record, live transcript, stop, process) runs without permissions.
- It writes screenshots and `report.json` to `$E2E_OUT`.

`scripts/e2e/make-fixtures.sh <out-dir>` makes the test audio with the macOS voices (`say`
and `afconvert`). The same command makes the same files on each Mac:

- `meeting.wav`: 29 s, two voices. It says "legal review", which the search check finds.
- `call.wav`: a 139 s call with `call.voice.wav`, `call.system.wav` and `call.live.jsonl`.
  The speech stops after 25 s. The silence after it lets the test press Stop. Your side
  has faint noise where nobody speaks, as most working microphones do.
- `models/`: links to `ggml-small.bin`, `ggml-silero-v6.2.0.bin` and `diarization/` in
  your Margin install, if they exist. Links use no disk space. Give this folder to
  `--seed-models` to skip the download.

```bash
bun run build && (cd src-tauri && cargo build)     # build what the e2e run uses
scripts/e2e/make-fixtures.sh /tmp/margin-fixtures
F=/tmp/margin-fixtures
node scripts/e2e/run.mjs --audio $F/meeting.wav --seed-models $F/models \
  --summaries fake-ollama --simulate $F/call.wav [--download]
```

Add `--dark` to run the pass in dark mode. `scripts/e2e/fake-ollama.py` and
`scripts/e2e/fake-claude.py` stand in for Ollama and the `claude` CLI. `$E2E_OUT` is
`/tmp/margin-e2e/out` by default. `E2E_BRIDGE_PORT`, `E2E_UI_PORT`, `E2E_OLLAMA_PORT` and
`CARGO_TARGET_DIR` move a run off the default ports and build folder. `E2E_TIMEOUT` (ms)
raises the default wait of each action, for a loaded machine. The comment at the
top of `run.mjs` lists every option.

### The calendars

`scripts/e2e/calendar.mjs` drives setup, Settings → Calendar and the offer in the window (D118).
The script itself stands in for every provider: calendar links, Google's sign-in and Google's
Calendar API. It records one of two meetings that start now, and waits until the meeting is in
the right folder. Then it records by hand and answers the question "Is this…?", during a recording
and after one. At the end it looks for each secret in every file of the sandbox:

```bash
node scripts/e2e/calendar.mjs --simulate $F/call.wav --seed-models $F/models [--shots <dir>]
```

A debug build has these doors for it. A release build has none of them:

- `MARGIN_CALENDAR_FAKE=127.0.0.1:<port>`: `https://host/path` goes to
  `http://127.0.0.1:<port>/host/path`, after all the checks of the address.
- `MARGIN_CALENDAR_EVERY_MS`: how often the watcher looks for a meeting.
- `MARGIN_GOOGLE_CLIENT_ID` and `MARGIN_GOOGLE_CLIENT_SECRET`, at run time.

`scripts/e2e/calendar-attack.mjs` sends a hostile feed to the backend, with no browser: a title that
wants to be code, 400 meetings at one time, and a restart in the middle. It takes the same
options, without `--shots`.

`scripts/e2e/calendar-rolling.mjs` shows that core takes the rolling pieces when a meeting has a
calendar event (D105, D118): for the calendars of the Mac, with a fake helper, for a link, and for a
start by hand, where core gets an empty event:

```bash
node scripts/e2e/calendar-rolling.mjs --audio $F/call.wav --seed-models $F/models
```

`--speed`, `--piece-secs`, `--only mac|link|hand` and `--keep` are the options. On Windows it runs the
parts `link` and `hand`, because there is no helper.

The unit tests of `src-tauri/src/calendar/` need no network. A test that reads or writes files
runs in a process and a home folder of its own (`calendar/sandbox.rs`). No test uses the real
Keychain or Credential Manager, except two that run only by hand. The second one is for Windows:

```bash
(cd src-tauri && cargo test the_store_of_this_system -- --ignored)
```

### Folders and Claude accounts

Two passes check the wall between Claude accounts (D107). Both use a stand-in for the
`claude` CLI, `src-tauri/tests/fake/claude.rs`. It signs in nobody and sends nothing. It
records what Margin gave it, and it reads all that Claude could read with those arguments.

- `cargo test --test wall` runs the real binary in sandboxes. Run it after each change that
  starts `claude`, moves a meeting file, or changes a prompt.
- `cargo test --test seams` runs the real binary where folders, added recordings, lost audio
  and Reset meet. It also checks that `--mcp`, `--claude-job`, `--claude-relay`, the worker
  and `--dev` start beside a running app.
- `cargo test --test killed` kills Margin on Windows at random moments and looks for processes that
  stay (D136). `MARGIN_KILL_ROUNDS=50` makes 50 kills of each kind.
- `cargo test --test wall_attacks`, `wall_attacks_2` and `wall_attacks_3` hold the tests of
  three independent reviews, and `mcp_attacks` and `mcp_attacks_3` those of *Connect Claude*
  (D113). Each one is a way through the wall. Do not weaken one to make it pass.
- `node scripts/e2e/folders.mjs [--shots <dir>]` drives the window in headless WebKit. It
  needs no audio and no models. It runs on macOS and on Windows.
- `node scripts/e2e/home.mjs [--shots <dir>]` does the same for the start page, the page of
  each folder, the search and the Trash (D120 to D123, D140). Its Trash step runs only in a tree that has the stand-in of
  `trashcan.rs`, so that no test fills your Trash.
- `node scripts/e2e/polish.mjs [--shots <dir>]` checks titles, *Copy*, the text size, the
  player and *Add to names and words* (D124 to D128). It also looks for cut controls in the
  narrowest window at 90% and 150%.

Three passes check the MCP server and *Connect Claude* (D113). They use a second stand-in,
`src-tauri/tests/fake/claude_mcp.rs`, and made-up Claude settings in a sandbox.

- `cargo test --test mcp` starts `margin --mcp` and talks to it over its protocol. Run it
  after each change to the server, to the folders or to the wall.
- `cargo test --test mcp_connect` adds and removes the entries, and starts them.
- `node scripts/e2e/connect.mjs [--shots <dir>]` drives the folder settings.

To look at the server by hand, use the MCP Inspector with a sandbox `HOME`:
`npx @modelcontextprotocol/inspector --cli <margin> --mcp --connection <id> --method tools/list`.

### Add a recording

`scripts/e2e/add-recording.mjs` checks the added recordings, the Notes and the phone folder
(D108), in a sandbox of its own:

```bash
node scripts/e2e/add-recording.mjs --audio $F/meeting.wav --seed-models $F/models [--m4a x.m4a]
node scripts/e2e/add-recording.mjs --audio $F/meeting.wav --no-processing
```

To check that no step needs ffmpeg, give the script a `PATH` that has none.

`--no-processing` leaves the jobs in the queue. Use it on a Windows PC that has a real
`.minutes` folder. It does not transcribe, so it does not open `voices.db`.
In a debug build with `MARGIN_HOME`, *Move to Trash* moves files to `$MARGIN_HOME/trash`, and
not to your Trash (`trashcan.rs`).
`margin --dev audio <file>` says what Margin finds in a file, and adds nothing.

### README screenshots

`scripts/e2e/screenshots.mjs` makes the images in `docs/images/`. It uses the same sandbox
and bridge as the end-to-end pass, adds a demo library (`scripts/e2e/demo-meetings.mjs`)
and takes each image at the default window size (1180 × 760, at 2×), in light and dark:

- `screenshot-light.png` and `screenshot-dark.png`: an open meeting with notes and a
  transcript with two named speakers.
- `settings-light.png` and `settings-dark.png`: Settings → Recording.

```bash
node scripts/e2e/screenshots.mjs --seed-models /tmp/margin-fixtures/models
```

If `pngquant` is installed, the script makes the images smaller.

## The developer CLI

The binary has a small developer CLI for the core integration. Before you use it, point
`MARGIN_HOME` and `HOME` at a temporary directory. `HOME` is necessary because minutes-core
always keeps `voices.db` in `~/.minutes`.

```bash
export MARGIN_HOME=/tmp/margin-test HOME=/tmp/margin-test/home
M=src-tauri/target/debug/margin
$M --dev models                          # download speech models (~520 MB)
$M --dev preflight call                  # the device checks Start runs, without recording
$M --dev permissions                     # the permission state, as JSON
$M --dev process meeting.wav "Title"     # process a WAV as a meeting, in-process, no summary
$M --dev queue meeting.wav "Title" notes.md   # what Stop does: queue + worker child
$M --dev list | read <file.md>
$M --dev rename <file.md> SPEAKER_2 Priya
$M --dev summarize <file.md> claude|ollama
$M --dev ask [--meeting <file.md>] "question" ["follow-up" ...]   # Ask, with timings
$M --dev live-replay <wav> [speed] [model]    # the live transcript, from a WAV
$M --dev rolling <wav> [segment-secs] [out.md]  # rolling transcription, one source
$M --dev rolling-job <wav> [speed] [--off] [--untitled]   # a whole job, with and without rolling
$M --dev reset [--meetings] [--models] [--voices]
$M --dev serve [port]                    # QA bridge for scripts/e2e
```

[perf.md](perf.md) uses the same CLI to measure latency, startup and idle cost.

## Windows

The Windows build (DECISIONS.md D61) records a call (D104) or a meeting in the room,
transcribes it and writes the meeting file. It has no Apple Speech and no notes from the
calendar. The
copy from the installer updates itself, and the Store updates the Store package
([Updates on Windows](#updates-on-windows)). Whisper runs on the graphics card through Vulkan, and on the CPU when
the PC has no usable one ([Whisper on the GPU](#whisper-on-the-gpu)).

### Requirements

- Windows 11, x64, on a CPU with AVX2. The same is true for a PC that runs the app.
- Rust from rustup, with the `stable-x86_64-pc-windows-msvc` toolchain.
- Visual Studio with the "Desktop development with C++" workload.
- CMake and LLVM. whisper.cpp needs CMake, and bindgen needs `libclang.dll`.
- bun, and Git for Windows. The scripts run in Git Bash.
- The Vulkan SDK and the Vulkan runtime files, for the Store build
  ([Whisper on the GPU](#whisper-on-the-gpu)). A `--cpu` build and a debug build do not
  need them.
- The `winapp` CLI, for the Store package.

### Build

```bash
export VULKAN_SDK="C:/Users/<you>/VulkanSDK/<version>"
scripts/build-windows.sh            # the Store build: src-tauri/target/vulkan/release/margin.exe
scripts/build-windows.sh --cpu      # Whisper on the CPU only: src-tauri/target/release/margin.exe
scripts/build-windows.sh --debug    # a debug build, CPU only, with the UI built in
scripts/build-windows.sh --installer  # the Store build and an installer ([The installer](#the-installer))
```

The script adds CMake and LLVM to the PATH, sets `LIBCLANG_PATH` and the whisper.cpp
variables below, builds, and puts the DLLs that `margin.exe` needs beside it. For a plain
`cargo build` or `cargo test`, set the same variables yourself:

```bash
export PATH="/c/Program Files/CMake/bin:/c/Program Files/LLVM/bin:$PATH"
export LIBCLANG_PATH="C:/Program Files/LLVM/bin"
export CMAKE_C_FLAGS_RELEASE="-MD -O2 -Ob2 -DNDEBUG" CMAKE_CXX_FLAGS_RELEASE="-MD -O2 -Ob2 -DNDEBUG"
export GGML_NATIVE=OFF
```

A release build takes about 15 minutes from nothing on an 8-core laptop, and 9 minutes
when only Margin's own code changed. Most of that is the link step (LTO).

### The whisper.cpp variables

Without the two `CMAKE_` variables, a release build compiles whisper.cpp with no
optimization. The app works, and Whisper is about 13 times slower: 190 s for 46 s of
audio, in place of 13 s. The `cmake` crate replaces CMake's flags for the Release
configuration, and the new flags have no `/O2` (UPSTREAM-PATCHES.md #21). The build of
`whisper-rs-sys` passes each `CMAKE_` and `GGML_` variable of the environment to CMake,
so the variables put the flags back. A debug build is not affected.

The build script does not see a change of these variables. After you change one, delete
`src-tauri/target/release/build/whisper-rs-sys` and build again.

`GGML_NATIVE=OFF` makes whisper.cpp use AVX2, FMA and F16C on every build PC. The
default, `ON`, uses what the CPU of the build PC has. A build PC with AVX-512 then gives
an app that stops on a PC without it. A CPU with no AVX2 cannot run either build.

A debug build from `cargo build` loads the UI from `http://localhost:1420`. Run
`bun run dev` beside it, or use `scripts/build-windows.sh --debug`.

### The ort-sys note

`ort-sys` 2.0.0-rc.10 copies `DirectML.dll` to the third folder above its `OUT_DIR`, and
to `examples` and `deps` in that folder. Before cargo 1.100 that folder was
`target/<profile>`, next to `margin.exe`. Cargo 1.100 changed the layout of the build
folder, and now it is `target/<profile>/build`. Two things follow:

- When Windows lets the build script make links (Developer Mode, or a shell with
  administrator rights), the script stops with an error at `build.rs:126`: the two
  folders do not exist. Make them first:
  `mkdir -p src-tauri/target/debug/build/examples src-tauri/target/debug/build/deps`.
- In every case `DirectML.dll` is in `target/<profile>/build`, not next to `margin.exe`.
  A bare `margin.exe` then loads the older `DirectML.dll` of Windows.

`scripts/build-windows.sh` does both steps. The `ort` pin stays (AGENTS.md).

### The DLLs beside margin.exe

| DLL | From | Why |
|---|---|---|
| `DirectML.dll` | the ONNX Runtime download of `ort-sys` | ONNX Runtime is linked into `margin.exe` and imports it. |
| `msvcp140.dll`, `msvcp140_1.dll`, `vcruntime140.dll`, `vcruntime140_1.dll` | Visual Studio, `VC\Redist\MSVC\<version>\x64\Microsoft.VC*.CRT` | whisper.cpp and ONNX Runtime use the Visual C++ runtime. A PC without it gives error 0xC0000135 and no window. |
| `vcomp140.dll` | Visual Studio, the `Microsoft.VC*.OpenMP` folder beside the one above | whisper.cpp uses OpenMP for its threads (D116). A PC without it does not start the app. |

ONNX Runtime and the WebView2 loader are linked into `margin.exe`. They need no DLL.

### Tests and the sandbox

On Windows the profile folder does not follow `HOME`. Set `USERPROFILE` too, and
`APPDATA` and `LOCALAPPDATA`, so that every folder Windows gives is in the sandbox:

```bash
S="$(cygpath -w /tmp/margin-test)"
export MARGIN_HOME="$S\\margin" HOME="$S\\home" USERPROFILE="$S\\home"
export APPDATA="$S\\home\\AppData\\Roaming" LOCALAPPDATA="$S\\home\\AppData\\Local"
export CARGO_HOME="C:\\Users\\<you>\\.cargo" RUSTUP_HOME="C:\\Users\\<you>\\.rustup"   # for cargo itself
```

One file still leaves the sandbox. minutes-core keeps `voices.db` in
`%USERPROFILE%\.minutes`, and it asks Windows for that folder, so no variable moves it
(UPSTREAM-PATCHES.md #1). Processing a meeting opens that file. Before a test run on a PC
that has real voices, link the folder into the sandbox, and remove the link afterwards:

```bash
cmd //c mklink //J "C:\\Users\\<you>\\.minutes" "$S\\dot-minutes"    # only if .minutes does not exist
cmd //c rmdir "C:\\Users\\<you>\\.minutes"                           # removes the link only
```

The end-to-end pass does this itself. It stops if a real `.minutes` folder exists.

Under `cargo test`, cargo puts every link folder of the build on the PATH. whisper.cpp
has many, and the PATH goes past the length that `cmd.exe` searches. A test that starts
a program through `cmd.exe` must give the full path of the program.

The end-to-end pass runs on Windows, against the Windows page. It leaves out the checks of
what the Windows app does not have, and prints their names. It needs Python 3 and `rustc`
for the stand-ins, and Git Bash for the fixtures. Get the models in a sandbox:

```bash
F=C:/margin-fixtures
scripts/e2e/make-fixtures.sh "$F"                       # with the Windows voices
HOME="$F/sandbox" MARGIN_HOME="$F/sandbox/margin" src-tauri/target/debug/margin.exe --dev models
node scripts/e2e/run.mjs --audio $F/meeting.wav --simulate $F/call.wav \
  --seed-models $F/sandbox/margin/state/models --summaries fake-ollama
```

`.github/workflows/windows-e2e.yml` runs the Rust tests and this pass on each pull request.
On a PC with a real `.minutes` folder, that is the only place where the pass runs.

### Record call

Core records the sound that the PC plays with WASAPI loopback (`wasapi-loopback`), and the
microphone with it. The two stems are beside the meeting, as on macOS. What differs:

- Loopback on many devices records after the volume control. `loudness.rs` and
  `capturewatch.rs` say how the live view handles that.
- A muted PC gives plain silence and no error. So does a call that plays on an output that
  Windows uses for nothing. Margin warns after a minute in which you speak.

### Open Margin when you sign in

The switch in Settings → General has two forms (D119, `win.rs`):

- The installer and a bare `margin.exe` write a value of the `Run` key of the current user,
  `"<path>\margin.exe" --at-login`, with the name `Margin Notes`. The uninstaller removes
  the value with the name of the product. An update keeps it. With `MARGIN_HOME` set, the
  name is `Margin Notes (test)`, so a test cannot change the entry of your own Margin.
- The Store package has a startup task in its manifest. It is off until the person turns it
  on. Margin asks Windows with the `StartupTask` API.

With `--at-login`, Margin starts in the notification area and shows no window. When the
person turns the entry off in Task Manager or in Windows Settings, the switch is off and
says where to turn it on. Margin cannot turn it on again. To see what Margin reads:

```bash
margin --dev login          # {"on":false,"blocked":null}
margin --dev login on
```

### Call suggestions

`calldetect.rs` has the rules, the same on both systems (D119). It looks every 5 s at which
programs have a microphone open. It asks on the second look, so 5 to 10 s after the start,
and one time for each call. A call is over after 2 minutes with no open microphone. While a
call records, sound on the call side also says that the call goes on. It does not ask while
it records, and not after Stop for the same call.

Only the reading of the system differs:

- `micwatch.rs` (Windows) reads the audio sessions of the active microphones. The names that
  count are file names, such as `huddle.exe`.
- `micwatch_mac.rs` (macOS) reads the process objects of Core Audio. The names that count are
  bundle ids, such as `com.google.Chrome`. An id also covers the ids below it. A helper
  with an id of its own belongs to the process that macOS holds responsible for it.

A name in `[call_detection] apps` of `config.toml` counts too: a file name on Windows. On
macOS it is a bundle id, the name of the app, or the file name of the program. To see what
Margin sees, and what one look costs:

```bash
margin --dev calls                    # {"processes":32,"using":["Zoom"]}
margin --dev calls --measure 1000     # CPU time of one look, in ms
margin --dev calls --all              # macOS: each process that Core Audio knows
```

Run `--all` during a real call to see the id of a program that Margin does not know.

To test without a microphone, a debug build reads `MARGIN_SIMULATE_CALLS`: a file that lists
the programs with an open microphone, one on each line. The end-to-end pass on macOS uses it.
To play a call program on Windows, build `scripts/e2e/mic-user.rs` with `rustc`, under a
name that `[call_detection] apps` of your sandbox lists. It opens the default microphone and
takes no sound from it.

### The recording chip

`chip_rules.rs` says when the chip shows, and the page is the same on both systems.
`chip_win.rs` makes the window on Windows (D119):

- It is a tool window that is never active (`WS_EX_TOOLWINDOW`, `WS_EX_NOACTIVATE`), above
  all others, at the right edge of the work area of the monitor of the main window.
- Margin shows and hides it with `ShowWindow`. Tauri's `show` makes a window active.
- Every 2 s it goes back on top, and to a screen that is there after a change of screens.
- The page cannot take the keyboard, so the keys of the chip (Tab, the arrows, Escape) do
  nothing on Windows. The window, the notification area and the shortcut do the same.

### Where the files are

| What | Where |
|---|---|
| Settings, state, models, logs | `%LOCALAPPDATA%\Margin` |
| Meetings, by default | `Meetings` in the Documents folder that Windows gives. With OneDrive backup on, that folder is in OneDrive. |
| Audio, with *Keep audio on this PC* on | `%USERPROFILE%\Margin Notes Audio` |
| Voices | `%USERPROFILE%\.minutes\voices.db` |

Nothing is written next to `margin.exe`.

### The browser keys

WebView2 is a browser. `win.rs` `tame_webview` turns off its keys (Ctrl+R, F5, Ctrl+P,
F12) and takes the browser items out of the context menu. A text field keeps Emoji, Cut,
Copy, Paste and Select all. To see the items that WebView2 offers, start the app with
`MARGIN_LOG=info,margin=debug`. Each right click writes a "context menu" line to
`margin.log`.

### The Store package

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package-msix.ps1
```

Run `scripts/build-windows.sh` first. The script needs the `winapp` CLI
(`winget install Microsoft.WinAppCli`). It writes two things into `release\windows`,
which git ignores:

- `layout`: the package folder. It has `margin.exe`, the DLLs beside it, `Assets`,
  `AppxManifest.xml` with the version and the CPU filled in, and `resources.pri`.
- `MarginNotes_<version>_x64.msix`: the package for Partner Center, not signed. The
  Store signs it. Margin 0.0.10 is package 1.0.10.0 (DECISIONS.md D61). The package is
  45 MB.

`-Cpu` packs the `--cpu` build in place of the Store build. That package is 28 MB.

`resources.pri` is the index that lets Windows pick a logo file by size and scale. The
script makes it with MakePri, and keeps every scale in the one file.

Windows does not install a package that is not signed. To test the app with its package
identity, register the package folder:

```powershell
winapp run release\windows\layout          # register the folder and start the app
winapp unregister release\windows\layout   # remove it, with its app data
```

This needs Developer Mode (Settings, System, For developers). Without it, `winapp run`
stops with "Developer Mode is not enabled on this machine". Developer Mode needs an
administrator.

A packaged run does not follow the sandbox variables, because Windows starts the app. It
writes to the real places:

| What | Where |
|---|---|
| Settings, state, models, logs | `%LOCALAPPDATA%\Packages\Askysh.MarginNotes_0f196q1bwh8q6\LocalCache\Local\Margin` |
| The WebView2 data | the same `LocalCache\Local`, in `com.akashmishra.margin` |
| Meetings | the folder that setup shows. The default is `Meetings` in Documents. |
| Audio, with *Keep audio on this PC* on | `%USERPROFILE%\Margin Notes Audio` |
| Voices | `%USERPROFILE%\.minutes\voices.db` |

A packaged run on 2026-11-17 confirmed the first three rows. `%LOCALAPPDATA%Margin` did
not appear, and the app wrote nothing into its own folder. That run gave no voice a
name, so it did not write `voices.db`. The file is not under `AppData`, so Windows does
not move it into the package.

`winapp unregister` removed the package data (207 MB with the Fast model) and the Start
menu entry. The meetings folder and `%USERPROFILE%.minutes` stayed.

So before a packaged test: check that the PC has no real Margin data, pick a temporary
meetings folder in setup, and keep the `.minutes` link from "Tests and the sandbox" in
place. Afterwards, unregister, and delete the meetings folder.

The microphone is different in a package. Windows asks the user once, with its own
prompt, and shows the package no microphone before the answer is yes. Margin asks for
the prompt at the first Record, and from the Allow button in setup and in Settings
(`win.rs` `request_microphone`). The registry has no entry for the package: the answer
comes from `AppCapability`. A new registration of the package folder asks again.

To see an error of the page, start the build outside the package with
`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`, and read the
exceptions over that port. A release build has no developer tools.

The Windows App Certification Kit (`appcert.exe`, with the Windows SDK) needs an
administrator, and a package that Windows can install. So it needs a test certificate
that the PC trusts.

To check the package folder without identity, start `release\windows\layout\margin.exe`
in the sandbox. The app must write nothing into that folder.

### The installer

For a PC without the Store, the script also makes a normal installer:

```bash
export VULKAN_SDK="C:/Users/<you>/VulkanSDK/<version>"
scripts/build-windows.sh --installer         # the GPU build
scripts/build-windows.sh --cpu --installer   # the CPU build
```

It builds as above, then runs `tauri bundle --bundles nsis`. The first run downloads
NSIS into `%LOCALAPPDATA%\tauri`. The result is
`release\windows\MarginNotes-setup-<version>.exe`, about 27 MB for the GPU build. It is
not signed, so SmartScreen warns before it runs.

`tauri.windows.conf.json` has the settings:

- `installMode` is `currentUser`. The installer asks for no administrator rights. It
  installs into `%LOCALAPPDATA%\Margin Notes`, and adds "Margin Notes" to the Start menu,
  to the desktop and to Apps (installed apps), with the publisher Askysh.
- `webviewInstallMode` is `downloadBootstrapper`. It adds nothing to the installer.
  Windows 11 has WebView2, so the step does nothing there. On a PC where WebView2 is
  missing, the installer downloads Microsoft's bootstrapper and installs it.
- The script gives the DLLs from [The DLLs beside margin.exe](#the-dlls-beside-marginexe)
  and the Vulkan loader as resources, so they go beside `margin.exe`, as in the Store
  package.
- With `MARGIN_UPDATER_KEY_PATH` and `MARGIN_UPDATER_KEY_PASSWORD_PATH`, the same
  variables as `scripts/release.sh`, the script signs the setup exe and writes
  `MarginNotes-setup-<version>.exe.sig` beside it. The in-app update needs it
  ([Updates on Windows](#updates-on-windows)). Without them it makes no `.sig`.

`tauri bundle` writes the bundle type into `margin.exe` in the build folder. The updater
reads it.

The installed app is not packaged, so it writes to the places in
[Where the files are](#where-the-files-are). WebView2 keeps its data in
`%LOCALAPPDATA%\com.akashmishra.margin`. Windows asks once for the microphone, with its
own prompt.

The uninstaller (Apps, Margin Notes, Uninstall) removes the install folder, the
shortcuts and the Apps entry. With "Delete the application data" checked, it also
removes `%LOCALAPPDATA%\com.akashmishra.margin` and the key
`HKCU\Software\Askysh\Margin Notes`. It never removes `%LOCALAPPDATA%\Margin` (settings
and models), the meetings folder, `%USERPROFILE%\Margin Notes Audio` or
`%USERPROFILE%\.minutes`.

Before that, `src-tauri/installer.nsh` runs `margin.exe --forget-calendar-links`, which deletes
the entries of Margin in the Credential Manager (D135). An update keeps them, and so does a new
setup exe that removes the old version first. An uninstall of the Store package runs no code of
Margin, so there the entries stay. Do a Reset first, or remove the entries that end in
`com.akashmishra.margin.calendar` by hand (Credential Manager, *Windows Credentials*).

### Updates on Windows

The copy from the installer updates itself, as the Mac app does (D38). The Store package
does not: the Store updates it, and a Store build must not update itself (D61). One
`margin.exe` serves both, so `win.rs` `installed_by_setup` decides at start:

- With package identity, the app runs from the Store package. No updater.
- With no bundle type in the exe (a plain `cargo build`), no updater.
- With no `uninstall.exe` beside the exe (the build folder, a layout folder, a copy
  elsewhere), no updater. There is no installer to update.

`margin.log` says `updater supported=true` or `false` at start. When the updater is off,
Settings has no Updates section on Windows.

The update file is the setup exe itself, with its `.sig`. The app reads the same
`latest.json` as the Mac app. `scripts/latest-json-windows.mjs` adds the Windows entry
to it:

```bash
bun scripts/latest-json-windows.mjs release/latest.json release/windows/MarginNotes-setup-<version>.exe.sig
```

The key is `windows-x86_64`. `tauri-plugin-updater` looks for `windows-x86_64-nsis`
first and then for `windows-x86_64` (`get_urls` in its `updater.rs`), so one entry is
enough. The URL is `https://github.com/askysh/margin/releases/download/v<version>/MarginNotes-setup-<version>.exe`.

How the plugin installs it on Windows:

- It checks the signature with the public key in `tauri.conf.json` before it saves the
  file.
- It writes the setup exe to `%TEMP%\Margin Notes-<version>-updater-<random>`, starts it
  with `/P /UPDATE`, and ends Margin Notes at once. Before that, Margin removes its tray
  icon (`on_before_exit`). The copy in `%TEMP%` stays after the update.
- The setup exe from the app has no Mark of the Web, so SmartScreen does not stop it.
- `/P` shows only a progress bar. The installer is for the current user, so Windows
  shows no UAC prompt. It asks the user nothing.
- "Restart to update" adds `/R`, so the installer starts the new version when it is done.
  Quit with an update downloaded installs it without `/R`, so the app stays closed.
- During a recording neither path installs, as on the Mac.
- `/UPDATE` keeps the shortcuts. Settings, models and meetings are not in the install
  folder, so they stay.

To test an update on one PC, make a test key and two installers with its public key:

```bash
T="$(cygpath -m "$TEMP/margin-update-test")"; mkdir -p "$T"
bunx tauri signer generate --ci -w "$T/test.key" -p test
printf test > "$T/key.pass"
# The public key from test.key.pub. An http endpoint needs dangerousInsecureTransportProtocol.
echo '{"plugins":{"updater":{"pubkey":"<test.key.pub>","dangerousInsecureTransportProtocol":true}}}' > "$T/low.json"
echo '{"version":"<a higher version>","plugins":{"updater":{"pubkey":"<test.key.pub>","dangerousInsecureTransportProtocol":true}}}' > "$T/high.json"
export MARGIN_UPDATER_KEY_PATH="$T/test.key" MARGIN_UPDATER_KEY_PASSWORD_PATH="$T/key.pass"
MARGIN_TAURI_CONFIG="$T/high.json" scripts/build-windows.sh --installer   # copy the exe and .sig away
MARGIN_TAURI_CONFIG="$T/low.json" scripts/build-windows.sh --installer
```

Install the lower one. Serve the higher exe, its `.sig` and a `latest.json` (made with
`MARGIN_UPDATE_BASE_URL=http://127.0.0.1:<port>`) from a local folder. Then start the
installed app with `MARGIN_UPDATE_ENDPOINT=http://127.0.0.1:<port>/latest.json`. The
version that the app shows comes from `Cargo.toml`, so a test build with only a higher
version in its config still shows the old number. The Apps entry and the file version of
`margin.exe` show the new one.

Tested on 2026-11-17 with 0.0.11 and a 0.0.12 test build, both signed with a test key:

- The installed 0.0.11 logged `updater supported=true`, found 0.0.12, and downloaded and
  verified it. The build-folder exe logged `updater supported=false`.
- During a recording, the banner said "It installs after this recording", and "Restart
  to update" was refused.
- "Restart to update": the setup ran with `/P /UPDATE /R /ARGS`, with no UAC prompt. The
  new version was running 7 s after the click. The Apps entry and the file version said
  0.0.12. `config.toml`, `prefs.json`, the model and the test meeting were the same byte
  for byte. The Start menu and desktop shortcuts stayed. A new check found no update.
- Quit from the notification area with an update downloaded: the setup ran with
  `/P /UPDATE`, and the app stayed closed. The next start was 0.0.12.
- A `latest.json` with the signature of another file: the app did not install it. The
  log and Settings, Updates said "The update's signature didn't match, so Margin Notes
  didn't install it."

### Whisper on the GPU

minutes-core passes a `vulkan` feature to whisper.cpp. Margin has the same feature. It is
off in `Cargo.toml`, so the macOS build and a plain `cargo build` do not get it.
`scripts/build-windows.sh` turns it on for the Store build (DECISIONS.md D63).

The build needs the Vulkan SDK from LunarG, for the headers, `vulkan-1.lib` and `glslc`.
The installer takes `copy_only=1`, which needs no administrator and changes no system
setting:

```powershell
vulkansdk-windows-X64-<version>.exe --root C:\Users\<you>\VulkanSDK\<version> --accept-licenses --default-answer --confirm-command install copy_only=1
```

The build also needs the Vulkan loader, `vulkan-1.dll`, to put beside `margin.exe`. It is
not in the SDK. LunarG has it in the "Runtime components" zip of the same release,
`VulkanRT-X64-<version>-Components.zip`, on the SDK download page. Unzip it, and copy
`VulkanRT-License.txt` and `x64\vulkan-1.dll` into `<VULKAN_SDK>\runtime`, with the `x64`
folder. Or set `VULKAN_RUNTIME` to another folder with the same two files. The loader is
open source (Apache 2.0 and MIT), and the license file goes into the package with it.
The laptop build used release 1.4.363.0.

The script gives the build folder a drive letter (`V:`, or `MARGIN_VULKAN_DRIVE`) while
it builds, and removes the letter at the end. whisper.cpp builds its shader tool in a
project inside the project, and from a normal folder those paths go past the 260
characters that MSBuild allows.

Measured on 2026-11-13: a Ryzen 7 6800H (8 cores), an RTX 3070 Ti Laptop GPU (8 GB), 231 s
of English speech, `margin --dev process`. The time is the transcription only. Speaker
separation adds 17 s to each run, on the CPU in both builds.

| Model | CPU | Vulkan, RTX 3070 Ti | Times real time, CPU | Times real time, Vulkan |
|---|---|---|---|---|
| `base` (Fast) | 14.3 s | 4.5 to 5.4 s | 16 | 43 to 51 |
| `small` (Balanced) | 45.0 s | 7.5 to 8.6 s | 5.1 | 27 to 31 |
| `large-v3-turbo` (Best) | 219.7 s | 10.9 to 11.3 s | 1.05 | 20 to 21 |

On the integrated Radeon graphics of the same laptop, `large-v3-turbo` took 16.0 s for
46 s of audio. The CPU took 65.7 s and the RTX 6.1 s.

What to know about a `vulkan` build:

- **Which GPU.** whisper.cpp uses the dedicated GPUs first. On the test laptop, device 0
  is the RTX and device 1 is the Radeon, and Whisper uses device 0. `MARGIN_LOG=debug`
  writes the list to `margin.log` ("ggml_vulkan: 0 = ..."). To force a device, set
  `GGML_VK_VISIBLE_DEVICES` to its number in that list.
- **No usable GPU.** The build falls back to the CPU. Tested with
  `VK_LOADER_DRIVERS_DISABLE=*`, which hides every driver, and with a device number that
  does not exist: the log says "no GPU found", and the meeting is written.
- **No `vulkan-1.dll` on the PC.** `margin.exe` imports `vulkan-1.dll`, and a PC has it
  only when a graphics driver installed it. So the build puts its own copy beside
  `margin.exe`. Windows looks in the folder of the exe first: the running app shows
  that copy in its list of modules, also on a PC that has one in `System32`. Not tested
  on a PC with no copy in `System32`.
- **The switch.** Settings, Transcription, "Use the graphics card" is on by default.
  Off sends Whisper to the CPU from the next start of the app: Margin sets
  `VK_LOADER_DRIVERS_DISABLE=*` for itself, and the log says "no GPU found"
  (UPSTREAM-PATCHES.md #23).
- **The first run.** The first transcription after an install takes about 15 s more. The
  driver compiles the shaders and keeps them.
- **The size.** `margin.exe` is 108 MB in place of 52 MB, and the package is 45 MB in
  place of 28 MB. The shaders are inside the exe.
- **Live transcript.** Not measured. The timing is for the transcript after Stop.

## Updating minutes-core

Margin uses minutes-core from upstream,
[silverstein/minutes](https://github.com/silverstein/minutes). Rolling transcription needs
the transcript checkpoint patch, which upstream merged in
[PR #1316](https://github.com/silverstein/minutes/pull/1316) and shipped in v0.33.0.
`src-tauri/Cargo.toml` pins minutes-core by tag or commit. The pin now is a commit of
`askysh/minutes`: `v0.34.2` (commit `1eeef6d`) plus the changes that DECISIONS.md D104 lists.
The script and the workflow below move the pin to upstream. Before you use them, check that the
new ref has all of these changes (UPSTREAM-PATCHES.md).

```bash
scripts/bump-upstream.sh v0.33.0      # an upstream tag (preferred)
scripts/bump-upstream.sh <full-sha>   # or a full 40-character commit SHA
```

The script does these steps:

1. It sets the `minutes-core` line in `src-tauri/Cargo.toml` to that tag or commit.
2. It re-seeds `src-tauri/Cargo.lock` from upstream's lock at the same ref.
3. It builds Margin and runs the tests.

Step 2 is necessary. Downstream crates do not see upstream's lockfile. Without it,
minutes-core's loose `ort` range resolves to a release that breaks `pyannote-rs`.

`--no-build` stops the script after the file edits, before step 3. The workflow below uses
it.

### Margin's patched copy of core

Since D80, `vendor/minutes-core/` holds core's crates at the pinned tag, with Margin's
patches on top, one commit each (UPSTREAM-PATCHES.md #52 to #62). The `[patch]` table at
the end of `src-tauri/Cargo.toml` points both `minutes-core` lines at that copy. Their tag
stays the one the copy was taken from. `build.rs` and the job facts read the tag and the
commit from `[workspace.metadata.upstream]` in `vendor/minutes-core/Cargo.toml`, so
Settings shows "v0.34.2 + Margin patches".

The bump script moves the pin, but the `[patch]` table still builds the copy in `vendor/`.
So a bump, and a pull request from the workflow below, test the old copy until the copy is
rebased onto the new ref. DECISIONS.md D80 has the steps of a rebase:

1. List the patch commits: `git log --oneline -- vendor/minutes-core`.
2. Run `scripts/bump-upstream.sh --no-build <ref>`.
3. Replace the crates and the extra files with the copies at `<ref>`, update
   `[workspace.metadata.upstream]` and the pruned `Cargo.lock`, and commit that alone.
4. Apply each patch commit in order. Where the code moved, adapt the patch, keep its
   default equal to upstream's, and say so in its entry.
5. Run `cargo build` and `cargo test` in `src-tauri`, and core's tests of the touched
   modules with their own `CARGO_TARGET_DIR`.
6. Drop a patch that upstream merged. With none left, delete `vendor/`, the `[patch]`
   table and `[workspace.metadata.upstream]`.

Margin turns a patch on in `corecfg.rs` only. Each patch is off by default, so a config
from another host decodes as upstream does. The patch values that Margin sets are in
D81 (fallback models), D82 (meeting chunks, text context) and D94 (no lead-in).

### The upstream-bump workflow

[`.github/workflows/upstream-bump.yml`](../.github/workflows/upstream-bump.yml) does the
bump for you when upstream publishes a release (DECISIONS.md D64). Every Monday it
compares the newest upstream release tag with the pin. Pre-releases do not count, the same
rule as the script. When the tag is newer, the workflow does these steps:

1. It runs `scripts/bump-upstream.sh --no-build <tag>` on a `macos-26` runner, then
   `cargo fetch` to add Margin's own crates to the lock.
2. It runs the UI type check and build, `cargo test --locked` and `cargo build --locked`.
3. It runs the end-to-end pass with fixtures from `scripts/e2e/make-fixtures.sh` and
   models that `margin --dev models` downloads. The report is the `e2e-report` artifact.
4. It pushes the branch `upstream/<tag>` and opens a pull request into `next-release`.
   The pull request has the old and new ref, links to the upstream changes, the result of
   each check and a checklist.

A failed check makes the pull request a draft. A broken bump is still useful to see early.
The workflow opens no second pull request for a tag. After you close one, a scheduled run
does not open it again.

To run it by hand, open **Actions**, then **upstream-bump**, then **Run workflow**. Leave
`ref` empty for the newest release tag. Or type a tag, or a full commit SHA on upstream
`main` that no tag has yet. From the terminal:

```bash
gh workflow run upstream-bump.yml                                # the newest release tag
gh workflow run upstream-bump.yml -f ref=<full-sha>              # a commit on upstream main
```

GitHub runs scheduled and manual workflows only from the default branch. So the workflow
starts to work after `next-release` merges into `main`.

Before you merge the pull request:

- Select **Approve workflows to run** on the pull request. The workflow token opened it,
  so GitHub does not start `ci.yml` without a person.
- Do the checklist in the pull request. The runner has no microphone, no system audio and
  no Apple Speech. Record one real call on a Mac before the release.

The repository setting **Settings > Actions > General > Allow GitHub Actions to create and
approve pull requests** must be on. Without it, the last job fails.

The pull request also starts `.github/workflows/windows-e2e.yml`, after a person approves
the workflows.

### The steps of a minutes-core bump

Margin keeps copies of some core behavior. A new core can change that behavior and leave
Margin's copy wrong. Do these steps for each move of the pin:

1. Read the upstream release notes and the commits since the pin. Look for changes to
   the chunker, `decode_groups.rs`, `transcript_checkpoint.rs`, the transcription settings
   and the job queue.
2. Run `scripts/bump-upstream.sh <tag-or-full-sha>`, or let `upstream-bump.yml` open the
   pull request. Do not edit `src-tauri/Cargo.lock` by hand. The core version that Settings
   shows, the core commit in the job facts and the first log line come from `Cargo.lock`
   (`build.rs`), so no other file needs an edit.
3. Review the pull request. A red test is a signal, not noise. Read the failure before you
   change the test.
4. Check the tests that guard Margin's copies of core behavior. Most of them read the
   pinned core source through `src-tauri/src/coresrc.rs`, which finds it with
   `cargo metadata --offline`:
   - `the_group_target_is_what_core_picks_for_whisper` in `piece_cut.rs`. It fails when
     core changes the group target that Margin copies.
   - `pieces_that_margin_cuts_pass_cores_check`,
     `a_cut_at_a_chunker_reset_inside_a_group_is_rejected` and
     `a_sparse_stem_gets_long_pieces_that_core_accepts` in `piece_cut.rs`. They run
     core's own `matches_span` on Margin's pieces. These are the acceptance tests. A red
     one means that core rejects pieces that Margin cuts.
   - `core_hashes_the_inputs_that_the_settings_key_covers` in `rolling.rs`. It checks that
     `settings_key` still covers the inputs of core's checkpoint fingerprint. A different
     fingerprint makes core reject every piece.
   - `core_still_logs_the_events_and_reasons_that_the_layer_counts` and
     `the_error_kinds_are_texts_that_core_has` in `jobfacts.rs`. They fail when core
     rewords a log line, a rejection reason or an error text that the job facts count.
   - `the_core_pin_in_cargo_toml_matches_the_lock` in `jobfacts.rs`. It fails when
     `Cargo.toml` and `Cargo.lock` name different refs.
   - `the_chunking_follows_the_jobs_config` and
     `with_padded_chunks_pieces_still_end_at_cuts_of_the_whole_plan` in `piece_cut.rs`,
     and `the_rolling_chunking_reads_the_pinned_values` in `corecfg.rs`. They fail when
     the rolling cutter and the final pass would plan with different chunking (D82).
5. Check by hand what no test checks. A green `cargo test` does not prove that core accepts
   Margin's pieces in a real run. Run `margin --dev rolling-job <wav> 4` in a sandbox.
   Then run the end-to-end pass (see "The end-to-end pass" above), with `--simulate` for a
   call.
6. Check that core accepts every piece that it is offered. The e2e check "rolling: pieces
   are transcribed during the recording and reused" compares the counts. The reset check
   at the end of the pass deletes the log, so for the numbers use the `rolling-job` run: in
   its `state/logs/margin.log`, each line "meeting transcription with checkpoint spans" must
   have `accepted` equal to `offered`. A piece that core rejects is transcribed again after
   Stop.
7. Update [UPSTREAM-PATCHES.md](../UPSTREAM-PATCHES.md) for each patch that the new core
   ships, and the decisions that name the old pin.
8. Measure again each claim that depends on the core version. The list is in
   [open-risks.md](open-risks.md). Two examples are the wait after Stop and the number of
   Whisper calls.

A change that Margin needs in minutes-core goes upstream as a pull request. Each
candidate is in [UPSTREAM-PATCHES.md](../UPSTREAM-PATCHES.md): what, why and where.
