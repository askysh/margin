// End-to-end QA: the real UI (built dist/) in headless WebKit, driven like a user, against
// the real backend (`margin --dev serve`) in a throwaway sandbox. Nothing touches your
// real settings, meetings or voices, and no macOS permission prompt can appear.
//
//   bun run build && (cd src-tauri && cargo build)
//   scripts/e2e/make-fixtures.sh /tmp/margin-fixtures    (on Windows, in Git Bash)
//   node scripts/e2e/run.mjs --audio /tmp/margin-fixtures/meeting.wav \
//     --seed-models /tmp/margin-fixtures/models --summaries fake-ollama \
//     --simulate /tmp/margin-fixtures/call.wav [--dark] [--download]
//
// make-fixtures.sh makes the audio this pass expects with the voices of the system: meeting.wav
// (two voices, says "legal review" for the search check) and call.wav with its stems and
// live transcript (long enough that the test, not the file, stops the call). It also links
// the small models from your Margin install into models/.
// --seed-models copies model files into the sandbox (skips a ~520 MB download).
// --summaries fake-ollama runs a stand-in Ollama (scripts/e2e/fake-ollama.py) so the whole
// summary flow is tested without a real model. "claude" needs your real HOME, so it is not
// offered here; use `margin --dev summarize` for that.
// --dark runs the whole pass in dark mode (for screenshots).
// --fast picks the Fast model (`base`) in setup, for a PC that does not keep up with Balanced,
// such as a CI runner with no graphics card. --seed-models then needs ggml-base.bin.
// --download also tests a real model switch + download (Fast model, ~148 MB).
// Ask (chat) runs against a stand-in claude (scripts/e2e/fake-claude.py), never the real one.
// Screenshots and report.json go to $E2E_OUT (default /tmp/margin-e2e/out).
// E2E_BRIDGE_PORT, E2E_UI_PORT, E2E_OLLAMA_PORT and CARGO_TARGET_DIR move a run off the defaults.
// E2E_TIMEOUT (ms) raises the default wait of every action, for a loaded machine.
//
// On macOS the pass runs a copy of debug/margin, not the build itself. The copy sits in
// $E2E_DIR/bin/ with margin-speech (if built) and a fake calendar-events. Core looks for
// that helper beside the running binary first, so the real helper (it reads your calendar)
// can never run. The fake writes its arguments to $E2E_DIR/calendar-helper.log and prints
// nothing. With `--status` it says the access is denied. The calendar is off in this pass,
// so a check asserts that the log is empty at the end.
//
// On Windows (DECISIONS.md D61, D104):
// - The sandbox is in the temp folder, and it sets USERPROFILE, APPDATA and LOCALAPPDATA too.
// - minutes-core keeps voices.db in the real profile folder on Windows, whatever the
//   environment says (UPSTREAM-PATCHES.md). So the pass links %USERPROFILE%.minutes to a
//   folder in the sandbox while it runs. It stops if a real .minutes folder is there.
//   A CI runner has none (.github/workflows/windows-e2e.yml).
// - The page is the Windows one: its names, its keys and its features. `ON` holds the
//   differences that the checks look for.
// - `macOnly` leaves out the checks of what the Windows app does not have: the calendar,
//   Apple Speech and, in a build folder, Updates. The pass prints them as skipped.
// - The call suggestion check opens the real default microphone with a stand-in program
//   (mic-user.rs), which gets no sound. It is skipped on a PC with no microphone, such as
//   a CI runner. On macOS the pass opens no microphone: a file lists the programs that have
//   one (MARGIN_SIMULATE_CALLS), so it needs no permission and your own calls do not count.
// - Open at login writes a value of the real Run key, with the test name
//   "Margin Notes (test)" (MARGIN_HOME is set). The pass deletes it at the end.
// - It needs Python 3 on the PATH, and rustc for the stand-in `claude` (fake-claude.rs).
import { webkit } from "playwright";
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { buildFakeClaude, compileStandIn, findPython } from "./fake-claude.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const argv = process.argv.slice(2);
const opt = (k, d) => (argv.includes(k) ? argv[argv.indexOf(k) + 1] : d);
const flag = (k) => argv.includes(k);
const audio = opt("--audio");
const seed = opt("--seed-models");
const summaries = opt("--summaries", "none");
// --simulate <wav>: debug builds play this file instead of the mic (MARGIN_SIMULATE_CAPTURE),
// with <wav>.voice.wav / .system.wav stems and <wav>.live.jsonl as the live transcript.
const simulate = opt("--simulate");
if (!audio) throw new Error("--audio <wav> is required");

const fast = flag("--fast");
const windows = process.platform === "win32";
if (windows) {
  // Windows refuses a read while core has the file locked, which is for a moment. Try again
  // for up to 5 s, as Margin does (fsutil.rs).
  const read = fs.readFileSync;
  fs.readFileSync = (...args) => {
    for (let tries = 0; ; tries++) {
      try {
        return read(...args);
      } catch (e) {
        if (e.code !== "EBUSY" || tries === 100) throw e;
        Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 50);
      }
    }
  };
}
const base = process.env.E2E_DIR || (windows ? path.join(os.tmpdir(), "margin-e2e") : "/tmp/margin-e2e");
const out = process.env.E2E_OUT || path.join(base, "out");
const home = path.join(base, "home");
const marginHome = path.join(base, "margin");
fs.rmSync(home, { recursive: true, force: true });
fs.rmSync(marginHome, { recursive: true, force: true });
fs.rmSync(out, { recursive: true, force: true });
fs.mkdirSync(out, { recursive: true });
fs.mkdirSync(home, { recursive: true });
if (seed) {
  const dest = path.join(marginHome, "state/models");
  fs.cpSync(seed, dest, { recursive: true });
}
const meetingsDir = path.join(home, "Documents/Meetings");
// With --simulate, rolling transcription asks for 8 s pieces. A piece still ends only where
// core closes a decode group (about 30 s of speech), so each stem of the call gets one piece.
// macOS: the programs with an open microphone, one on each line. Debug builds read this file
// in place of the system (calldetect.rs).
const callList = path.join(base, "calls.txt");
fs.rmSync(callList, { force: true });
const inCall = (program) => fs.writeFileSync(callList, `${program}\n`);
const noCall = () => fs.rmSync(callList, { force: true });
// Windows programs find the profile and the data folders through these three.
const windowsHome = windows ? { USERPROFILE: home, APPDATA: path.join(home, "AppData", "Roaming"), LOCALAPPDATA: path.join(home, "AppData", "Local") } : {};
const env = { ...process.env, HOME: home, MARGIN_HOME: marginHome, ...windowsHome, ...(windows ? {} : { MARGIN_SIMULATE_CALLS: callList }), ...(simulate ? { MARGIN_SIMULATE_CAPTURE: path.resolve(simulate), MARGIN_ROLLING_PIECE_SECS: "8" } : {}) };
const builtDir = path.join(process.env.CARGO_TARGET_DIR || path.join(root, "src-tauri/target"), "debug");
let bin = path.join(builtDir, windows ? "margin.exe" : "margin");
// macOS: run a copy with a fake calendar helper beside it (see the header).
const calendarLog = path.join(base, "calendar-helper.log");
if (!windows) {
  const copyDir = path.join(base, "bin");
  fs.rmSync(copyDir, { recursive: true, force: true });
  fs.mkdirSync(copyDir, { recursive: true });
  for (const name of ["margin", "margin-speech"]) {
    if (fs.existsSync(path.join(builtDir, name))) fs.copyFileSync(path.join(builtDir, name), path.join(copyDir, name));
  }
  fs.writeFileSync(path.join(copyDir, "calendar-events"), `#!/bin/sh\nprintf '%s\\n' "$*" >> '${calendarLog}'\n[ "$1" = "--status" ] && echo '{"calendar_access":"denied"}'\nexit 0\n`);
  for (const name of fs.readdirSync(copyDir)) fs.chmodSync(path.join(copyDir, name), 0o755);
  fs.rmSync(calendarLog, { force: true });
  bin = path.join(copyDir, "margin");
}
// Windows: send the real %USERPROFILE%.minutes (voices.db) into the sandbox with a junction.
const realMinutes = windows ? path.join(os.homedir(), ".minutes") : null;
if (realMinutes) {
  const linked = fs.lstatSync(realMinutes, { throwIfNoEntry: false });
  if (linked && !linked.isSymbolicLink()) throw new Error(`${realMinutes} exists. The pass cannot keep voices.db out of it on Windows, so it stops.`);
  if (linked) fs.rmdirSync(realMinutes);
  const target = path.join(base, "dot-minutes");
  fs.rmSync(target, { recursive: true, force: true });
  fs.mkdirSync(target, { recursive: true });
  fs.symlinkSync(target, realMinutes, "junction");
  process.on("exit", () => {
    try {
      if (fs.lstatSync(realMinutes).isSymbolicLink()) fs.rmdirSync(realMinutes);
    } catch {}
  });
  // Ctrl-C and a kill from a script end the process without the exit event.
  for (const signal of ["SIGINT", "SIGTERM", "SIGBREAK"]) process.on(signal, () => process.exit(130));
}
// Windows: Open at login is in the registry, which does not follow the sandbox. With
// MARGIN_HOME set, Margin uses a value of its own.
const RUN = String.raw`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`;
const APPROVED = String.raw`HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run`;
const RUN_VALUE = "Margin Notes (test)";
const reg = (...args) => {
  try {
    return execFileSync("reg.exe", args, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
  } catch {
    return "";
  }
};
const forgetLoginValue = () => [RUN, APPROVED].forEach((key) => reg("delete", key, "/v", RUN_VALUE, "/f"));
if (windows) {
  forgetLoginValue();
  process.on("exit", forgetLoginValue);
}
// Ports can be moved so several runs (one per checkout) don't collide.
const port = { bridge: process.env.E2E_BRIDGE_PORT || "4545", ui: process.env.E2E_UI_PORT || "4174", ollama: process.env.E2E_OLLAMA_PORT || "11435" };

const procs = [];
// A pass that crashes must not leave the bridge or the stand-ins running.
process.on("exit", () => procs.forEach((p) => p.kill()));
const start = (cmd, args, extra = {}) => {
  const p = spawn(cmd, args, { env, cwd: root, stdio: ["ignore", "pipe", "pipe"], ...extra });
  const log = fs.createWriteStream(path.join(out, `${path.basename(cmd)}.log`));
  p.stdout.pipe(log);
  p.stderr.pipe(log);
  procs.push(p);
  return p;
};
start(bin, ["--dev", "serve", port.bridge]);
if (summaries === "fake-ollama") start(findPython(), ["-I", path.join(root, "scripts/e2e/fake-ollama.py"), port.ollama, path.join(out, "ollama-requests.log")]);
// Vite runs in this Node, not through bunx: on Windows, stopping bunx leaves Vite running.
start(process.execPath, [path.join(root, "node_modules/vite/bin/vite.js"), "preview", "--port", port.ui, "--strictPort"]);
await new Promise((r) => setTimeout(r, 2500));

const results = [];
let step = 0;
// Why the next checks cannot run, or null. A check that needs a meeting which an earlier check
// did not get says so, and does not wait for it. It does not count as passed.
const nothing = () => null;
let missing = nothing;
async function check(name, fn) {
  step++;
  const id = String(step).padStart(2, "0");
  const reason = missing();
  if (reason) {
    results.push({ id, name, ok: false, notRun: reason });
    console.log(`---- ${id} ${name}: not run, ${reason}`);
    return;
  }
  try {
    await fn();
    results.push({ id, name, ok: true });
    console.log(`ok   ${id} ${name}`);
  } catch (e) {
    // A timeout's first line says only "Timeout exceeded". The call log names the locator.
    const lines = String(e?.message ?? e).split("\n");
    const waited = lines.find((l) => /waiting for /.test(l));
    const error = waited ? `${lines[0]} (${waited.trim().replace(/^- /, "")})` : lines[0];
    results.push({ id, name, ok: false, error });
    console.log(`FAIL ${id} ${name}: ${error}`);
  }
  await page.screenshot({ path: path.join(out, `${id}-${name.replace(/[^a-z0-9]+/gi, "-").toLowerCase()}.png`), animations: "disabled" }).catch(() => {});
}
// Core's speaker model puts turns of the two Windows voices under one speaker. Core names a
// voice only when every part of that speaker matches, so it names nobody in this audio.
const voicesDiffer = !windows;
// What the Windows app does not have (see the header).
const skipped = [];
const macOnly = windows
  ? async (name) => {
      skipped.push(name);
      console.log(`skip    ${name}`);
    }
  : check;
// WebKit loads no recording on a Windows PC with no sound device, such as a CI runner: the
// player gets no length and no error.
const hasSound = !windows || execFileSync("powershell", ["-NoProfile", "-Command", "@(Get-CimInstance Win32_SoundDevice).Count"], { encoding: "utf8" }).trim() !== "0";
const withSound = hasSound
  ? check
  : async (name) => {
      skipped.push(name);
      console.log(`skip    ${name}: this PC has no sound device`);
    };
// The names and keys that src/platform.ts gives the page.
const ON = windows
  ? { app: "Margin Notes", device: "PC", tray: "notification area", mod: "Control", recordKeys: /Ctrl\+Shift\+R/, login: /Open Margin Notes when you sign in/ }
  : { app: "Margin", device: "Mac", tray: "menu bar", mod: "Meta", recordKeys: /⌘⇧R/, login: /Open Margin when you log in/ };
const assert = (cond, msg) => {
  if (!cond) throw new Error(msg);
};
const dev = (...a) => execFileSync(bin, ["--dev", ...a], { env, encoding: "utf8" });
const meetingFiles = () => (fs.existsSync(meetingsDir) ? fs.readdirSync(meetingsDir).filter((f) => f.endsWith(".md")) : []);
// D96: a title typed after the first piece started does not name the file. It reaches the
// frontmatter when the meeting is ready, so look for the file by the title in it.
const fileTitled = (title) => meetingFiles().find((f) => new RegExp(`^title: ["']?${title}["']?$`, "m").test(readMeeting(f)));
const readMeeting = (f) => fs.readFileSync(path.join(meetingsDir, f), "utf8");

// Margin does not save a recording of less than one second. The simulated microphone reads its
// WAV files before it gives audio, which takes seconds in a debug build on a busy machine. So a
// check that stops a short recording waits for the audio, not for a fixed time.
const audioRecorded = async (secs = 2) => {
  const wav = path.join(marginHome, "state/current.wav");
  const from = Date.now();
  while (!fs.existsSync(wav) || fs.statSync(wav).size < 44 + secs * 32000) {
    assert(Date.now() - from < 60000, `less than ${secs} s of audio after 60 s`);
    await new Promise((r) => setTimeout(r, 100));
  }
  console.log(`     ${secs} s of audio after waiting ${Date.now() - from} ms`);
};

const browser = await webkit.launch();
// src/platform.ts looks for "Windows" in the user agent, as WebView2 has it.
// Headless WebKit on Windows draws in software. One spinner takes 1.3 cores there, and none
// with reduced motion. A runner has two cores, and Whisper needs them while a spinner shows.
const agent = windows ? { reducedMotion: "reduce", userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15" } : {};
const ctx = await browser.newContext({ viewport: { width: 1180, height: 760 }, deviceScaleFactor: 2, colorScheme: flag("--dark") ? "dark" : "light", ...agent });
const page = await ctx.newPage();
if (process.env.E2E_TIMEOUT) page.setDefaultTimeout(Number(process.env.E2E_TIMEOUT));
const consoleErrors = [];
page.on("pageerror", (e) => consoleErrors.push(e.message));
page.on("console", (m) => {
  if (m.type() !== "error") return;
  const { url } = m.location();
  // With no sound device the player never reads its recording, and that load can time out.
  if (!hasSound && url.includes("/asset?")) return;
  consoleErrors.push(url && !m.text().includes(url) ? `${m.text()} (${url})` : m.text());
});
await page.addInitScript(`window.__E2E_BRIDGE__ = "http://127.0.0.1:${port.bridge}";`);
await page.addInitScript({ path: path.join(root, "scripts/e2e/bridge-shim.js") });
// The notepad button asks the app to resize its window. Here the page is resized instead:
// 480 wide, or back to 1180.
await page.exposeFunction("__e2eNotepad", async () => {
  const wide = page.viewportSize().width >= 760;
  await page.setViewportSize({ width: wide ? 480 : 1180, height: 760 });
});
await page.addInitScript(() => (window.__E2E__.onNotepad = () => window.__e2eNotepad()));
// Record what the page copies and which sounds it plays, without needing a clipboard or speakers.
await page.addInitScript(() => {
  window.__copied = [];
  window.__plays = [];
  Object.defineProperty(navigator, "clipboard", { value: { writeText: async (t) => void window.__copied.push(t), write: async ([item]) => void window.__copied.push(await (await item.getType("text/plain")).text()) }, configurable: true });
  const play = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function () {
    window.__plays.push(this.currentSrc || this.src);
    this.muted = true; // the pass makes no sound
    return play.call(this);
  };
});
const copied = () => page.evaluate(() => window.__copied.at(-1) ?? "");
const plays = () => page.evaluate(() => window.__plays.map((s) => s.split("/").pop()));
// Every event the backend sent, including system notifications the app would show.
const bridgeEvents = async () => (await (await fetch(`http://127.0.0.1:${port.bridge}/events?since=0`)).json());
await page.goto(`http://localhost:${port.ui}`);
const ui = (sel) => page.locator(sel);
// The keys that edit text come from the system, not from the page: on Windows WebKit
// takes Ctrl+A and Ctrl+End where macOS takes ⌘A and ⌘↓.
const SELECT_ALL = windows ? "Control+A" : "Meta+A";
const TO_END = windows ? "Control+End" : "Meta+ArrowDown";
const button = (name) => page.getByRole("button", { name, exact: false });
// Settings is a page with a section nav, not a dialog.
const settingsPage = () => page.getByRole("region", { name: "Settings" });
const settingsNav = () => page.getByRole("navigation", { name: "Settings sections" });
const goSection = async (label) => {
  await settingsNav().getByRole("button", { name: label, exact: true }).click();
  await settingsPage().getByRole("heading", { level: 1, name: label === "About" ? ON.app : label, exact: true }).waitFor();
};
const openSettings = async (section = "General") => {
  if (!(await settingsPage().isVisible())) await page.getByRole("button", { name: "Settings", exact: true }).click();
  await settingsPage().waitFor();
  await goSection(section);
};
const closeSettings = async () => {
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await settingsPage().waitFor({ state: "detached" });
};

// ---------------------------------------------------------------- onboarding
// Where the setup header sits on each step: it must not move as the content changes height.
const setupHeaderTops = [];
const noteSetupHeader = async () => setupHeaderTops.push(Math.round((await page.locator(".ob-head").boundingBox()).y));
await check("onboarding shows on first run", async () => {
  await page.getByText("Notes in your words.").waitFor({ timeout: 8000 });
  await noteSetupHeader();
});
await check("name step saves your name (Return continues)", async () => {
  await page.getByLabel("Your name, so transcripts can label you").fill("Maya Chen");
  await page.keyboard.press("Enter");
  await page.getByText("Where should meetings go?").waitFor();
  const cfg = fs.readFileSync(path.join(marginHome, "config.toml"), "utf8");
  assert(cfg.includes('name = "Maya Chen"'), "identity.name not written");
  assert(/\[summarization\][^[]*engine = "none"/s.test(cfg), "summarization.engine not explicit none");
  assert(/\[calendar\][^[]*enabled = false/s.test(cfg), "calendar not disabled");
  assert(!fs.existsSync(meetingsDir), "default folder created before it was chosen");
});
await check("setup step: Documents and Balanced preselected, saved, download starts", async () => {
  await page.getByRole("radio", { name: /Documents/ }).waitFor();
  await noteSetupHeader();
  assert((await page.getByRole("radio", { name: /Documents/ }).getAttribute("aria-checked")) === "true", "Documents not preselected");
  assert((await page.getByRole("radio", { name: /Balanced/ }).getAttribute("aria-checked")) === "true", "Balanced not preselected");
  assert(!fs.existsSync(meetingsDir), "default folder created before Continue");
  if (fast) await page.getByRole("radio", { name: /Fast/ }).click();
  await button("Continue").click();
  await page.getByText(`Let ${ON.app} hear the meeting.`).waitFor();
  assert(fs.existsSync(meetingsDir), "meetings folder not created");
  const cfg = fs.readFileSync(path.join(marginHome, "config.toml"), "utf8");
  // TOML writes a path with backslashes in single quotes.
  assert(cfg.includes(`output_dir = "${meetingsDir}"`) || cfg.includes(`output_dir = '${meetingsDir}'`), "output_dir not saved");
  const model = fast ? "base" : "small";
  assert(new RegExp(`\\[transcription\\][^[]*model = "${model}"`, "s").test(cfg), `model not saved as ${model}`);
  await page.getByText(/Models ready|Downloading /).waitFor({ timeout: 10000 });
  assert((await page.evaluate(() => window.__E2E__.calls)).includes("download_models"), "download not started on setup");
});
await check("permissions step explains and never prompts", async () => {
  if (windows) {
    await page.getByText(/records the sound that this PC plays, and Windows does not ask for that/).waitFor();
    assert((await page.getByText("System audio", { exact: true }).count()) === 0, "Windows has no System audio permission");
  } else {
    // A given permission adds an "Allowed" badge to the title, so match its start.
    await page.locator(".perm-title", { hasText: /^System audio/ }).waitFor();
    await page.getByText(`${ON.app} asks here only for the sound`).waitFor();
  }
  await noteSetupHeader();
  await page.keyboard.press("Enter");
  await page.getByText("Want summaries too?").waitFor();
});
await check("summaries step: none preselected and saved", async () => {
  assert((await page.getByRole("radio", { name: /No summaries/ }).getAttribute("aria-checked")) === "true", "No summaries not preselected");
  await noteSetupHeader();
  const claudeChoice = await page.getByRole("radio", { name: /Claude, through/ }).innerText();
  assert(!/[\\/]claude/.test(claudeChoice), `the Claude choice shows a path: ${claudeChoice}`);
  await button("Continue").click();
  await page.getByText("Add your calendar?").waitFor();
  const cfg = fs.readFileSync(path.join(marginHome, "config.toml"), "utf8");
  assert(/\[summarization\][^[]*engine = "none"/s.test(cfg), "summaries choice not saved");
});
await check("calendar step: nothing is added, the QA bridge refuses the calendars of the Mac, and Return goes on (D67, D118)", async () => {
  await page.getByText(/It never records by itself/).waitFor();
  const rows = await page.locator(".ob-steps li").evaluateAll((all) => new Set(all.map((li) => li.offsetTop)).size);
  assert(rows === 1, `the names of the steps take ${rows} lines`);
  if (!windows) {
    // The bridge never asks for Calendars access.
    await button("Add from this Mac").click();
    await page.getByRole("alert").filter({ hasText: "The QA bridge cannot ask for Calendars access. Turn this on in the Margin app." }).waitFor({ timeout: 15000 });
  }
  const calendars = JSON.parse(fs.readFileSync(path.join(marginHome, "calendars.json"), "utf8"));
  assert(calendars.sources.length === 0, "a calendar was added without access");
  await page.evaluate(() => document.activeElement?.blur());
  await page.keyboard.press("Enter");
  await page.getByText("You're ready.").waitFor();
  await noteSetupHeader();
  assert(new Set(setupHeaderTops).size === 1, `the setup header moved between steps: ${setupHeaderTops}`);
  await page.getByText(/Margin Desk is in Settings → Knowledge/).waitFor();
});
await check("ready step shows how to record, then setup finishes", async () => {
  await page.getByText(`From the ${ON.tray}.`).waitFor();
  await page.getByText(ON.recordKeys).first().waitFor();
  const keysRow = await page.locator(".ways li").nth(2).innerText();
  assert(/every app/.test(keysRow), `shortcut row does not say where the keys work: ${keysRow}`);
  await page.getByText("Models ready").waitFor({ timeout: seed ? 15000 : 600000 });
  await button("Start using Margin").click();
  await page.getByText(/Your first meeting starts here/).waitFor({ timeout: 8000 });
  assert(JSON.parse(fs.readFileSync(path.join(marginHome, "prefs.json"), "utf8")).onboarding_complete, "prefs not saved");
});

// ---------------------------------------------------------------- record a call (simulated mic)
if (simulate) {
  await check("record a call: live notepad opens", async () => {
    await page.getByRole("button", { name: "Record call", exact: true }).click();
    await page.getByLabel("Meeting title").waitFor({ timeout: 10000 });
    await page.locator(".rule-live").waitFor();
    await page.locator(".row-live").waitFor();
  });
  await macOnly("a call recording is kept while a call program has the microphone", async () => {
    const sentinel = path.join(marginHome, "state/extend.sentinel");
    fs.rmSync(sentinel, { force: true });
    inCall("us.zoom.xos");
    // The call detector looks every 5 s. The simulated capture does not take the signal away.
    const until = Date.now() + 15000;
    while (!fs.existsSync(sentinel) && Date.now() < until) await page.waitForTimeout(500);
    assert(fs.existsSync(sentinel), "core's silence timers were not reset");
    fs.rmSync(sentinel, { force: true });
  });
  await check("live transcript streams with You / Them", async () => {
    await page.getByLabel("Meeting title").fill("QA live call");
    await page.locator(".row-live", { hasText: "QA live call" }).waitFor({ timeout: 3000 });
    await page.getByLabel("Your notes").click();
    await page.keyboard.type("- risk: download size");
    await page.locator(".live-line").nth(3).waitFor({ timeout: 45000 });
    const who = await page.locator(".live-speaker").allInnerTexts();
    assert(who.includes("You") && who.includes("Them"), `speakers seen: ${who.join(",")}`);
    const first = await page.locator(".live-line").first().innerText();
    assert(first.includes("launch plan"), `first line: ${first}`);
  });
  // While this file exists, the debug worker waits at "separating speakers", so the checks
  // below can look at a meeting that is open while core still processes it.
  const hold = path.join(marginHome, "e2e-hold-speakers");
  const drafts = path.join(marginHome, "drafts");
  const draftFiles = () => (fs.existsSync(drafts) ? fs.readdirSync(drafts) : []);
  let stoppedAt = 0;
  await check("notes keep the keyboard after Settings, and a key on the bare page goes to them (D73)", async () => {
    const notes = page.locator('.page-live [aria-label="Your notes"]');
    const focused = () => page.evaluate(() => document.activeElement?.getAttribute("aria-label") ?? document.activeElement?.tagName);
    // During a recording, Settings opens on Recording and the toolbar says it records.
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    await settingsPage().waitFor();
    const openedOn = (await settingsNav().locator('[aria-current="page"]').textContent()).trim();
    assert(openedOn === "Recording", `Settings opened on ${openedOn} during a recording`);
    assert(await page.locator(".rec-control .rec-label").isVisible(), "Settings does not say it is recording");
    await goSection("General");
    await closeSettings();
    await page.locator(".page-live").waitFor();
    assert((await focused()) === "Your notes", `focus after Back: ${await focused()}`);
    // With nothing to type in, a letter moves the focus to the notes and is typed at their end.
    const before = await notes.inputValue();
    await page.evaluate(() => document.activeElement.blur());
    assert((await focused()) === "BODY", `focus after blur: ${await focused()}`);
    await page.keyboard.press("q");
    assert((await focused()) === "Your notes", `focus after a key on the bare page: ${await focused()}`);
    assert((await notes.inputValue()) === `${before}q`, `notes after the key: ${await notes.inputValue()}`);
    // Leave the notes as they were, with the caret at the end, for the check that follows.
    await page.keyboard.press("Backspace");
    assert((await notes.inputValue()) === before, "the test key was not removed");
  });
  await check("a silent microphone alert offers Change microphone, which opens Settings on Recording", async () => {
    const view = async () => (await (await fetch(`http://127.0.0.1:${port.bridge}/invoke`, { method: "POST", body: JSON.stringify({ cmd: "recorder_view", args: {} }) })).json()).value;
    const emit = (payload) => page.evaluate((p) => window.__E2E__.emit("recorder", p), payload);
    const live = await view();
    await emit({ ...live, capture_alert: "QA: the microphone is silent", capture_alert_mic: true });
    try {
      await page.locator(".page-live .callout-error").getByRole("button", { name: "Change microphone" }).click();
      await settingsPage().waitFor();
      assert((await settingsNav().locator('[aria-current="page"]').textContent()).trim() === "Recording", "Change microphone did not open Recording");
      await closeSettings();
      await emit({ ...live, capture_alert: "QA: the other side is silent", capture_alert_mic: false });
      await page.locator(".page-live .callout-error", { hasText: "QA: the other side is silent" }).waitFor();
      assert((await page.getByRole("button", { name: "Change microphone" }).count()) === 0, "Change microphone shows for an alert that is not about the microphone");
    } finally {
      await emit(await view());
    }
    await page.locator(".page-live .callout-error").waitFor({ state: "detached", timeout: 5000 });
  });
  await check("rolling makes a piece of each stem before Stop", async () => {
    // A piece ends only where core closes a decode group (D102). Wait until both stems have one.
    const pieces = async () => (await bridgeEvents()).filter((e) => e.event === "rolling").map((e) => e.payload.pieces).at(-1) ?? 0;
    const until = Date.now() + 150000;
    while ((await pieces()) < 2 && Date.now() < until) await page.waitForTimeout(1000);
    assert((await pieces()) >= 2, `pieces before Stop: ${await pieces()}`);
  });
  await check("typing right up to Stop keeps every word", async () => {
    assert(await page.locator(".page-live").isVisible(), "the call ended by itself before Stop: its pieces took longer than its audio");
    fs.writeFileSync(hold, "");
    await page.keyboard.press("Enter");
    await page.keyboard.type("last words before stop");
    await page.getByRole("button", { name: "Stop" }).click();
    stoppedAt = Date.now();
    await page.getByText(/Transcribing|Queued|Telling speakers apart|Saving/).first().waitFor({ timeout: 15000 });
  });
  missing = () => (stoppedAt ? null : "the test did not stop the call");
  await check("right after Stop, the live transcript shows as a draft", async () => {
    await page.locator(".draft-transcript .live-line").nth(3).waitFor({ timeout: 3000 });
    const waited = Date.now() - stoppedAt;
    assert(await page.locator(".steps").isVisible(), "processing steps not shown next to the draft");
    await page.getByText("Draft from the live transcript. The final transcript replaces it.").waitFor();
    const first = await page.locator(".draft-transcript .live-line").first().innerText();
    assert(first.includes("launch plan"), `first draft line: ${first}`);
    const who = await page.locator(".draft-transcript .live-speaker").allInnerTexts();
    assert(who.includes("You") && who.includes("Them"), `draft speakers: ${who.join(",")}`);
    assert(draftFiles().some((f) => f.endsWith(".live.json")), `live draft not kept with the job: ${draftFiles().join(", ")}`);
    // When Stop happened, and the time since (D58).
    const since = await page.locator(".since-stop").innerText();
    assert(/^Stopped at \d{1,2}:\d\d[\s\S]*\d+s ago$/.test(since.trim()), `since Stop: ${since}`);
    console.log(`     draft shown ${waited} ms after Stop`);
  });
  let liveFile = null;
  let liveJobId = null;
  await check("the meeting opens while speakers are still being separated", async () => {
    await page.getByText("Finishing: separating speakers…").waitFor({ timeout: 180000 });
    assert((await page.getByLabel("Meeting title").inputValue()) === "QA live call", "did not land on the processed meeting");
    await page.locator(".turn").first().waitFor();
    const jobs = await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("list_jobs"));
    const job = jobs.find((j) => j.title === "QA live call");
    assert(job && job.state === "diarizing", `job is ${job?.state}, not still separating speakers`);
    assert(await page.getByLabel("Meeting title").isDisabled(), "title editable while core still writes the file");
    assert((await page.locator(".chip").count()) === 0, "speaker rename offered while core still writes the file");
    assert((await page.getByLabel("Your notes").getAttribute("readonly")) === null, "notes locked while finishing");
    // D96: a title typed after the first piece started does not name the file, so find it from the job.
    assert(job.output_path && fs.existsSync(job.output_path), `no meeting file yet: ${job.output_path}`);
    liveJobId = job.id;
    liveFile = job.output_path;
    // The page and the transcript column must survive the update (checked below).
    await page.evaluate(() => {
      document.querySelector(".page-meeting").dataset.e2eSame = "1";
      const col = document.querySelector(".transcript-col");
      col.scrollTop = 40;
      // The first transcript line in view, and where it is. The speaker chips appear above the
      // lines when the job completes, so scrollTop changes. The line in view must not move.
      const top = col.getBoundingClientRect().top;
      const rows = [...col.querySelectorAll(".turn")];
      const i = rows.findIndex((r) => r.getBoundingClientRect().bottom > top);
      window.__e2eScroll = i >= 0 && { i, text: rows[i].querySelector(".turn-text").textContent, at: rows[i].getBoundingClientRect().top - top };
    });
  });
  missing = () => (liveFile ? null : "the call has no meeting file");
  await check("notes typed while it finishes go to the draft, not the file", async () => {
    const before = fs.readFileSync(liveFile, "utf8");
    await page.getByLabel("Your notes").click();
    await page.keyboard.press(TO_END);
    await page.keyboard.press("Enter"); // continues the list with "- "
    await page.keyboard.type("typed while finishing");
    await page.getByText("Saved", { exact: true }).waitFor({ timeout: 5000 });
    assert(fs.readFileSync(liveFile, "utf8") === before, "the meeting file was written while core still works on it");
    const draft = draftFiles().find((x) => x.endsWith(".md") && x !== "current.md");
    assert(draft && fs.readFileSync(path.join(drafts, draft), "utf8").endsWith("- typed while finishing"), `draft: ${draft}`);
    // Typed just before the job completes.
    await page.keyboard.type(" (just typed)");
  });
  let liveMd = null;
  await check("when the job completes, the open meeting updates in place", async () => {
    fs.rmSync(hold, { force: true });
    await page.locator(".finishing").waitFor({ state: "detached", timeout: 120000 });
    await page.locator(".chip").first().waitFor({ timeout: 5000 });
    assert(await page.evaluate(() => document.querySelector(".page-meeting")?.dataset.e2eSame === "1"), "the meeting view was rebuilt, not updated");
    const scroll = await page.evaluate(() => {
      const col = document.querySelector(".transcript-col");
      const was = window.__e2eScroll;
      const row = was && col.querySelectorAll(".turn")[was.i];
      if (row?.querySelector(".turn-text").textContent !== was?.text) return { was, now: null };
      return { was, now: row ? row.getBoundingClientRect().top - col.getBoundingClientRect().top : null };
    });
    assert(scroll.was && scroll.now !== null && Math.abs(scroll.now - scroll.was.at) <= 2, `the transcript line in view moved: ${JSON.stringify(scroll)}`);
    assert(!(await page.getByLabel("Meeting title").isDisabled()), "title still locked");
    assert((await page.getByLabel("Your notes").inputValue()).endsWith("- typed while finishing (just typed)"), "the latest edit was lost");
    await page.getByText("Saved", { exact: true }).waitFor({ timeout: 5000 });
    await page.waitForTimeout(300);
    liveMd = fs.readFileSync(liveFile, "utf8");
    const notes = liveMd.slice(liveMd.indexOf("## Notes"), liveMd.indexOf("## Transcript"));
    assert(notes === "## Notes\n\n- risk: download size\n- last words before stop\n- typed while finishing (just typed)\n\n", "notes not exact:\n" + notes);
    assert(draftFiles().every((f) => f === "current.md"), `drafts left: ${draftFiles().join(", ")}`);
  });
  missing = () => (liveMd ? null : "the meeting of the call did not get ready");
  await check("the meeting shows its Start and Stop times and when it was ready", async () => {
    // The test call is under a minute, so its start and Stop show as one time (D58).
    const when = await page.locator(".meta-parts").first().innerText();
    assert(/\d:\d\d/.test(when) && !/(\d+:\d\d\s*[AP]?M?)\s*–\s*\1/.test(when), `start and Stop: ${when}`);
    const ready = await page.locator(".meta-ready").innerText();
    assert(/^Ready at [\s\S]+ after Stop$/.test(ready), `ready line: ${ready}`);
    // The typed title is in the file now, and its marker is gone (D96), so the job is found by id.
    assert(/^title: ["']?QA live call["']?$/m.test(liveMd), "the typed title is not in the frontmatter");
    const job = (await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("list_jobs"))).find((j) => j.id === liveJobId);
    assert(job.recording_started_at && job.recording_finished_at && job.ready_at, `job times: ${JSON.stringify(job)}`);
    const wait = (Date.parse(job.ready_at) - Date.parse(job.recording_finished_at)) / 1000;
    assert(wait > 0 && wait < 600, `ready ${wait} s after Stop`);
    console.log(`     ready ${wait.toFixed(1)} s after Stop`);
  });
  await check("sound cues play on start, stop and ready", async () => {
    const heard = await plays();
    for (const cue of ["cue-start.wav", "cue-stop.wav", "cue-complete.wav"]) assert(heard.includes(cue), `${cue} not played (${heard.join(", ")})`);
    const r = await page.evaluate(() => fetch("audio/cue-start.wav").then((x) => [x.status, x.headers.get("content-type")]));
    assert(r[0] === 200, `cue file not served: ${r}`);
  });
  await check("transcript rows use the same names as the speaker chips", async () => {
    const chips = new Set(await page.locator(".chip").allInnerTexts());
    const rows = new Set(await page.locator(".turn-speaker").allInnerTexts());
    for (const r of rows) assert(chips.has(r), `row label "${r}" has no chip (${[...chips].join(", ")})`);
  });
  await check("call stems give speaker separation", async () => {
    const labels = [...new Set([...liveMd.matchAll(/^\[([^\]]+?) \d+:\d\d\]/gm)].map((m) => m[1]))];
    assert(labels.length >= 2, `labels: ${labels.join(", ")}`);
    fs.writeFileSync(path.join(out, "live-call.md"), liveMd);
  });
  await check("rolling: pieces are transcribed during the recording and reused", async () => {
    const events = await bridgeEvents();
    const stopped = events.findIndex((e) => e.event === "recording-stopped");
    const before = events.slice(0, stopped).filter((e) => e.event === "rolling").map((e) => e.payload);
    const last = before.at(-1);
    assert(last && last.pieces >= 2 && !last.stopped, `progress before Stop: ${JSON.stringify(last)}`);
    // Core checks each piece against the final audio and settings before it reuses it.
    const log = fs.readFileSync(path.join(marginHome, "state/logs/margin.log"), "utf8");
    const used = [...log.matchAll(/checkpoint spans (?:source=\w+ )?offered=(\d+) accepted=(\d+)/g)].map((m) => [+m[1], +m[2]]);
    const offered = used.reduce((n, [o]) => n + o, 0);
    const accepted = used.reduce((n, [, a]) => n + a, 0);
    assert(used.length === 2 && accepted === offered && accepted === last.pieces, `offered ${offered}, accepted ${accepted}, pieces ${last.pieces}`);
  });
  await check("rolling: the meeting matches a normal run", async () => {
    // The audio this meeting recorded (kept beside it, with its stems), processed after
    // Stop only, in a separate sandbox.
    const recorded = liveFile.replace(/\.md$/, ".wav");
    assert(fs.existsSync(recorded.replace(/\.wav$/, ".voice.wav")), "no recorded stems beside the meeting");
    const sb = path.join(base, "batch");
    fs.rmSync(sb, { recursive: true, force: true });
    fs.mkdirSync(path.join(sb, "home"), { recursive: true });
    fs.cpSync(seed, path.join(sb, "margin/state/models"), { recursive: true });
    const benv = { ...process.env, HOME: path.join(sb, "home"), MARGIN_HOME: path.join(sb, "margin"), ...(windows ? { USERPROFILE: path.join(sb, "home") } : {}) };
    // This run has its own config. It must use the same model.
    if (fast) fs.writeFileSync(path.join(sb, "margin/config.toml"), fs.readFileSync(path.join(marginHome, "config.toml"), "utf8").replace(meetingsDir, path.join(sb, "home/Documents/Meetings")));
    // The final pass of the meeting used the title when the first piece started (D96). This run has none.
    execFileSync(bin, ["--dev", "process", recorded], { env: benv, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
    const dir = path.join(sb, "home/Documents/Meetings");
    const batch = fs.readFileSync(path.join(dir, fs.readdirSync(dir).find((f) => f.endsWith(".md"))), "utf8");
    const words = (md) => md.slice(md.indexOf("## Transcript")).replace(/^\[[^\]]*\]/gm, "").toLowerCase().replace(/[^a-z0-9' ]+/g, " ").split(/\s+/).filter(Boolean);
    const [a, b] = [words(batch), words(liveMd)];
    let prev = [...Array(b.length + 1).keys()];
    for (let i = 1; i <= a.length; i++) {
      const cur = [i];
      for (let j = 1; j <= b.length; j++) cur[j] = Math.min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
      prev = cur;
    }
    const wer = prev[b.length] / Math.max(a.length, 1);
    fs.writeFileSync(path.join(out, "batch-call.md"), batch);
    console.log(`     rolling vs batch: ${b.length} / ${a.length} words, WER ${(wer * 100).toFixed(1)}%`);
    assert(a.length > 20 && wer <= 0.05, `WER ${(wer * 100).toFixed(1)}% over ${a.length} words`);
  });
}

missing = nothing;
// ---------------------------------------------------------------- a meeting arrives
const notesFile = path.join(base, "notes.md");
fs.writeFileSync(notesFile, "- download size is the #1 risk\n- offer Fast model, upgrade later\n## Follow-ups\n- [ ] ask legal about pricing\n");
if (simulate) {
  await macOnly("no question after Stop about the call that Margin recorded", async () => {
    await page.waitForTimeout(12000);
    assert((await page.locator(".call-banner").count()) === 0, "the recorded call is offered again");
    noCall();
  });
}
await check("stopped recording is processed while the app is open", async () => {
  dev("queue", audio, "QA launch sync", notesFile);
  await page.locator(".row-job").first().waitFor({ timeout: 10000 });
  await page.locator(".row").filter({ hasText: "QA launch sync" }).first().waitFor({ timeout: 120000 });
  await page.locator(".row-job").waitFor({ state: "detached", timeout: 120000 });
});
let mdPath = null;
await check("a 'meeting ready' notification is sent for it", async () => {
  const ready = (await bridgeEvents()).filter((e) => e.event === "notify" && e.payload.title === "Meeting ready");
  const n = ready.find((e) => e.payload.body.includes("QA launch sync"));
  assert(n, `no notification: ${JSON.stringify(ready.map((e) => e.payload.body))}`);
  assert(n.payload.meeting?.includes("qa-launch-sync"), `notification opens ${n.payload.meeting}`);
});
await check("meeting file has the exact notes and a transcript", async () => {
  const f = meetingFiles().find((x) => x.includes("qa-launch-sync"));
  assert(f, `meeting not found in ${meetingFiles().join(", ")}`);
  mdPath = path.join(meetingsDir, f);
  const md = fs.readFileSync(mdPath, "utf8");
  assert(md.includes("## Notes\n\n- download size is the #1 risk\n- offer Fast model, upgrade later\n### Follow-ups\n- [ ] ask legal about pricing\n"), "notes not spliced verbatim");
  assert(md.includes("## Transcript"), "no transcript");
  assert(/\[SPEAKER_\d+ \d+:\d\d\]/.test(md), "no speaker labels");
});
const noLaunchSync = () => (mdPath ? null : "there is no meeting QA launch sync");
const noFollowUp = () => noLaunchSync() ?? (meetingFiles().some((f) => f.includes("qa-follow-up")) ? null : "there is no meeting QA follow-up");
missing = noLaunchSync;
await check("open the meeting from the sidebar", async () => {
  await page.locator(".row").filter({ hasText: "QA launch sync" }).first().click();
  await page.locator(".turn").first().waitFor();
  assert((await page.getByLabel("Meeting title").inputValue()) === "QA launch sync", "wrong meeting opened");
  assert((await page.locator(".chip").count()) >= 2, "expected at least 2 speaker chips");
});

// ---------------------------------------------------------------- notes editing
await check("editing notes saves into the file and keeps the frontmatter", async () => {
  const before = fs.readFileSync(mdPath, "utf8");
  const fmBefore = before.slice(0, before.indexOf("\n---", 3) + 4);
  const editor = page.getByLabel("Your notes");
  await editor.click();
  await page.keyboard.press(TO_END);
  // The last line is a task item: Enter continues it, a second Enter ends the list.
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await page.keyboard.type("- decided: ship Fast by default");
  await page.getByText("Saved", { exact: true }).waitFor({ timeout: 5000 });
  const after = fs.readFileSync(mdPath, "utf8");
  assert(after.startsWith(fmBefore), "frontmatter changed");
  assert(after.includes("- decided: ship Fast by default"), "typed note not in file");
  assert(after.indexOf("## Notes") < after.indexOf("## Transcript"), "section order broken");
});
await check("list continuation: Enter after a bullet starts a new bullet", async () => {
  await page.keyboard.press("Enter");
  await page.keyboard.type("auto bullet");
  await page.getByText("Saved", { exact: true }).waitFor({ timeout: 5000 });
  await page.waitForTimeout(800);
  assert(fs.readFileSync(mdPath, "utf8").includes("- auto bullet"), "Enter did not continue the list");
});

// ---------------------------------------------------------------- playback and copy
await withSound("play the recording and jump from a transcript time", async () => {
  await page.locator(".player").waitFor({ timeout: 5000 });
  await page.waitForFunction(() => (document.querySelector(".player audio")?.duration ?? 0) > 1, null, { timeout: 10000 });
  const turn = page.locator(".turn").nth(2);
  const ts = await turn.locator(".ts-btn").innerText();
  const [m, sec] = ts.split(":").map(Number);
  await turn.locator(".ts-btn").click();
  await page.waitForFunction(() => !document.querySelector(".player audio").paused, null, { timeout: 5000 });
  const at = await page.evaluate(() => document.querySelector(".player audio").currentTime);
  assert(Math.abs(at - (m * 60 + sec)) < 1.5, `jumped to ${at}, wanted ${ts}`);
  await page.locator(".turn.playing").first().waitFor({ timeout: 3000 });
  await page.getByRole("button", { name: "Pause recording" }).click();
  assert(await page.evaluate(() => document.querySelector(".player audio").paused), "pause did nothing");
});
await check("the player gets byte ranges of the recording, and nothing outside the folder", async () => {
  // The bridge, like the asset protocol, serves byte ranges and nothing outside the folder.
  await page.locator(".player audio").waitFor({ state: "attached", timeout: 5000 });
  const wav = await page.evaluate(() => document.querySelector(".player audio").src);
  const r = await fetch(wav, { headers: { Range: "bytes=0-99" } });
  assert(r.status === 206 && (await r.arrayBuffer()).byteLength === 100, `range: ${r.status}`);
  const outside = await fetch(`http://127.0.0.1:${port.bridge}/asset?path=${encodeURIComponent(path.join(base, "silence.wav"))}`);
  assert(outside.status === 404, `file outside the folder served: ${outside.status}`);
});
await check("copy the transcript and the whole meeting as Markdown", async () => {
  await page.locator(".actions").getByRole("button", { name: "Copy", exact: true }).click();
  await page.getByRole("menuitem", { name: /Transcript/ }).click();
  await page.locator(".toast", { hasText: "Transcript copied." }).waitFor();
  const t = await copied();
  assert(/^\[Speaker 1 0:00\] /.test(t) && !t.includes("SPEAKER_"), `transcript copy: ${t.slice(0, 80)}`);
  await page.locator(".actions").getByRole("button", { name: "Copy", exact: true }).click();
  await page.getByRole("menuitem", { name: /Whole meeting/ }).click();
  const all = await copied();
  assert(all.startsWith("# QA launch sync\n") && !all.includes("\n---\n"), `meeting copy starts: ${all.slice(0, 60)}`);
  assert(all.includes("## Notes\n\n- download size is the #1 risk") && all.includes("## Transcript\n\n[Speaker 1 0:00]"), "meeting copy is missing a part");
});

// ---------------------------------------------------------------- rename
await check("rename a speaker everywhere and remember the voice", async () => {
  await page.locator(".chip.unnamed").first().click();
  assert((await page.locator(".popover input:not([type])").getAttribute("placeholder")) === "Type the person's name", "the rename field has no hint");
  assert(await button("Rename everywhere").isDisabled(), "Rename everywhere is enabled with no name");
  await page.locator(".popover input:not([type])").fill("Priya");
  await button("Rename everywhere").click();
  await page.locator(".toast").filter({ hasText: /Renamed to Priya/ }).waitFor({ timeout: 8000 });
  await page.locator(".chip", { hasText: "Priya" }).waitFor();
  const md = fs.readFileSync(mdPath, "utf8");
  assert(/\[Priya \d+:\d\d\]/.test(md), "transcript label not renamed");
  assert(/speaker_map:\n- speaker_label: SPEAKER_\d+\n  name: Priya/.test(md), "speaker_map not written");
  assert(md.includes("- Priya"), "attendees not updated");
  assert(md.includes("- decided: ship Fast by default"), "rename lost notes");
});
await check("the saved voice shows in Settings", async () => {
  await openSettings("Voices");
  await page.getByRole("list", { name: `Voices ${ON.app} recognizes` }).getByText("Priya", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Forget Priya" }).waitFor();
  await closeSettings();
});
await check("a second meeting with the same voice is labelled automatically", async () => {
  dev("queue", audio, "QA follow-up");
  await page.locator(".row").filter({ hasText: "QA follow-up" }).first().waitFor({ timeout: 120000 });
  await page.locator(".row-job").waitFor({ state: "detached", timeout: 120000 });
  const f = meetingFiles().find((x) => x.includes("qa-follow-up"));
  const md = fs.readFileSync(path.join(meetingsDir, f), "utf8");
  await page.locator(".row").filter({ hasText: "QA follow-up" }).first().click();
  if (!voicesDiffer) return assert(md.includes("## Transcript"), "no transcript");
  assert(/\[Priya \d+:\d\d\]/.test(md), "Priya not recognised in the second meeting");
  await page.locator(".chip", { hasText: "Priya" }).waitFor();
});

await check("click a person to see only their meetings", async () => {
  await page.locator(".row").filter({ hasText: "QA launch sync" }).first().click();
  await page.locator(".person-btn", { hasText: "Priya" }).first().click();
  await page.locator(".filter-pill", { hasText: "Priya" }).waitFor();
  const rows = await page.locator(".list .row-title").allInnerTexts();
  assert((!voicesDiffer || rows.some((r) => r.includes("QA follow-up"))) && rows.some((r) => r.includes("QA launch sync")), `rows: ${rows.join(" | ")}`);
  assert(!rows.some((r) => r.includes("QA live call")), `a meeting without Priya is listed: ${rows.join(" | ")}`);
  await page.getByRole("button", { name: "Show all meetings" }).click();
  await page.locator(".filter-pill").waitFor({ state: "detached" });
});
await check("action items from the frontmatter can be ticked and copied", async () => {
  const fixture = path.join(meetingsDir, "2026-11-01-qa-actions.md");
  fs.writeFileSync(fixture, [
    "---", "title: QA actions", "type: meeting", "date: 2026-11-01T10:00:00+05:30", "duration: 30m",
    "attendees:", "- Priya", "action_items:",
    "- assignee: Priya", "  task: send the deck", "  due: Friday", "  status: open",
    "- assignee: unassigned", "  task: book the room", "  status: open", "---", "",
    "## Summary", "", "- We planned the launch.", "",
    "> Agent input coverage: complete. 1/1 source chunks; 29 transcript bytes and 0 user-note bytes. All source chunks were processed in 1 model calls.", "",
    "## Action Items", "", "- [ ] @Priya: send the deck", "- [ ] book the room", "",
    "## Transcript", "", "[Priya 0:00] Let's plan the launch.", "",
  ].join("\n"), { mode: 0o600 });
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.locator(".row").filter({ hasText: "QA actions" }).first().click();
  const items = page.locator(".action-items li");
  await items.first().waitFor({ timeout: 5000 });
  assert((await items.count()) === 2, `items: ${await items.count()}`);
  assert((await items.first().innerText()).includes("Priya · due Friday"), await items.first().innerText());
  const plain = await page.locator(".summary-block > .eyebrow").allInnerTexts();
  assert(!plain.some((h) => /^action items$/i.test(h.trim())), `checklist shown twice: ${plain.join(", ")}`);
  // Core's delivery report after a summary is a debug record: hidden in the view, kept in the file.
  assert(!(await page.locator(".page-meeting").innerText()).includes("Agent input coverage"), "the coverage report shows");
  await page.getByRole("checkbox", { name: "send the deck" }).click();
  await page.waitForFunction(() => document.querySelector('[aria-label="send the deck"]')?.getAttribute("aria-checked") === "true");
  await page.waitForTimeout(600);
  const md = fs.readFileSync(fixture, "utf8");
  assert(/task: send the deck\n  due: Friday\n  status: done/.test(md), "frontmatter status not done");
  assert(md.includes("- [x] @Priya: send the deck") && md.includes("- [ ] book the room"), "body checkbox not ticked");
  assert(md.includes("> Agent input coverage: complete."), "the coverage report was dropped from the file");
  await page.locator(".action-items").getByRole("button", { name: "Copy" }).click();
  assert((await copied()) === "- [x] @Priya: send the deck (due Friday)\n- [ ] book the room", `copied: ${await copied()}`);
});
await check("a call shows one name for each person, and a rename names every label (D106)", async () => {
  const fixture = path.join(meetingsDir, "2026-11-02-qa-one-name.md");
  const body = [
    "---", "title: QA one name", "type: meeting", "date: 2026-11-02T11:00:00+05:30", "duration: 1m", "---", "",
    "## Transcript", "", "[SPEAKER_0 0:00] [MICROPHONE] Shall we start?", "[SPEAKER_2 0:05] [SYSTEM] Yes, I am ready.",
    "[MICROPHONE 0:10] Good.", "[SYSTEM 0:15] The plan is short.", "",
  ].join("\n");
  fs.writeFileSync(fixture, body, { mode: 0o600 });
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.locator(".row").filter({ hasText: "QA one name" }).first().click();
  await page.locator(".turn", { hasText: "The plan is short." }).waitFor({ timeout: 5000 });
  const chips = async () => (await page.locator(".chip").allInnerTexts()).join(", ");
  assert((await chips()) === "You, Speaker 1", `chips: ${await chips()}`);
  await button("Show file labels").click();
  assert((await chips()) === "SPEAKER_0, SPEAKER_2, MICROPHONE, SYSTEM", `file labels: ${await chips()}`);
  await button("Show people").click();
  assert(fs.readFileSync(fixture, "utf8") === body, "looking at the labels changed the file");
  await page.locator(".chip", { hasText: "Speaker 1" }).click();
  await page.locator(".popover input:not([type])").fill("Ravi");
  await button("Rename everywhere").click();
  await page.locator(".chip", { hasText: "Ravi" }).waitFor({ timeout: 8000 });
  const md = fs.readFileSync(fixture, "utf8");
  assert(md.includes("[Ravi 0:05] [SYSTEM] Yes, I am ready.") && md.includes("[Ravi 0:15] The plan is short."), "a label of the person was not renamed");
  assert(md.includes("[SPEAKER_0 0:00] [MICROPHONE]") && md.includes("[MICROPHONE 0:10] Good."), "the rename changed another person");
});
await check("a speaker labelled UNKNOWN shows as Unknown speaker with the unnamed chip, and the file keeps it (D76)", async () => {
  const fixture = path.join(meetingsDir, "2026-11-02-qa-unknown-speaker.md");
  const body = [
    "---", "title: QA unknown speaker", "type: meeting", "date: 2026-11-02T10:00:00+05:30", "duration: 1m", "---", "",
    "## Transcript", "", "[UNKNOWN 0:00] First line of a stretch that matched no speaker.", "[SPEAKER_00 0:05] Second line.", "",
  ].join("\n");
  fs.writeFileSync(fixture, body, { mode: 0o600 });
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.locator(".row").filter({ hasText: "QA unknown speaker" }).first().click();
  const chip = page.locator(".chip", { hasText: "Unknown speaker" });
  await chip.waitFor({ timeout: 5000 });
  assert((await chip.getAttribute("class")).includes("unnamed"), "the Unknown speaker chip is not the unnamed chip");
  assert(!(await page.locator(".chip", { hasText: /^UNKNOWN$/ }).count()), "a chip shows the raw label UNKNOWN");
  const rows = await page.locator(".turn-speaker").allInnerTexts();
  assert(rows[0] === "Unknown speaker" && rows[1] === "Speaker 1", `row labels: ${rows.join(", ")}`);
  assert(fs.readFileSync(fixture, "utf8") === body, "opening the meeting changed the file");
  assert(fs.readFileSync(fixture, "utf8").includes("[UNKNOWN 0:00]"), "the file lost the UNKNOWN label");
});
await check("a calendar meeting: names from addresses, a long title, the length before Play, speaker numbers with no gap (D109, D106)", async () => {
  const fixture = path.join(meetingsDir, "2026-11-03-qa-calendar.md");
  const long = "QA calendar review of the regional numbers with the partner team, the platform team and everyone from the finance department";
  const people = ["maya.chen@example.com", "daniel.okafor@example.com", ...["a", "b", "c", "d", "e", "f"].map((x) => `guest.${x}uthor@example.com`)];
  const body = [
    "---", `title: ${long}`, "type: meeting", "date: 2026-11-03T10:00:00+05:30", "duration: 72m 4s", "attendees:", ...people.map((p) => `- ${p}`), "---", "",
    "## Transcript", "", "[SPEAKER_0 0:00] One.", "[UNKNOWN 0:03] Two.", "[SPEAKER_1 0:05] Three.", "",
  ].join("\n");
  fs.writeFileSync(fixture, body, { mode: 0o600 });
  // A WAV whose header says 0 bytes of audio, as a recording that was never finished leaves it.
  const wav = Buffer.alloc(44 + 32000);
  wav.write("RIFF", 0); wav.writeUInt32LE(36 + 32000, 4); wav.write("WAVEfmt ", 8); wav.writeUInt32LE(16, 16);
  wav.writeUInt16LE(1, 20); wav.writeUInt16LE(1, 22); wav.writeUInt32LE(16000, 24); wav.writeUInt32LE(32000, 28);
  wav.writeUInt16LE(2, 32); wav.writeUInt16LE(16, 34); wav.write("data", 36);
  fs.writeFileSync(fixture.replace(/\.md$/, ".wav"), wav);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.locator(".row").filter({ hasText: "QA calendar review" }).first().click();
  await page.waitForFunction((t) => document.querySelector(".title-input")?.value === t, long, { timeout: 5000 });
  const line = page.locator(".people");
  await line.waitFor({ timeout: 5000 });
  const names = async () => (await line.locator(".person").allTextContents()).map((t) => t.replace(/,$/, ""));
  assert((await names())[0] === "Daniel Okafor" && !(await line.innerText()).includes("@"), `people: ${await line.innerText()}`);
  assert((await line.locator(".person-btn").first().getAttribute("title")).startsWith("daniel.okafor@example.com"), "the address is not in the tooltip");
  await line.getByRole("button", { name: "+3 more" }).click();
  assert((await names()).length === 8 && (await names()).at(-1) === "You", `all people: ${(await names()).join(" | ")}`);
  const edges = await page.evaluate(() => {
    const col = document.querySelector(".notes-col").getBoundingClientRect();
    return [...document.querySelectorAll(".person, .meta-parts > span, .title-shown")].every((e) => e.getBoundingClientRect().right <= col.right);
  });
  assert(edges, "the header runs out of its column");
  assert(/0:00 \/ 1:12:04/.test(await page.locator(".player-time").innerText()), `player: ${await page.locator(".player-time").innerText()}`);
  // Two lines with "…" at rest, all of the title while you edit it, and one line in the file.
  const height = () => page.locator(".title-field").evaluate((e) => Math.round(e.getBoundingClientRect().height));
  const title = page.getByLabel("Meeting title");
  const rest = await height();
  await page.locator(".title-field").hover();
  await page.waitForFunction((t) => document.querySelector(".title-field").title.startsWith(t), long, { timeout: 5000 }).catch(() => assert(false, "a cut title is not in the tooltip"));
  await title.click();
  assert((await height()) > rest, `title height: ${rest} at rest, ${await height()} while editing`);
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => document.activeElement?.getAttribute("aria-label") !== "Meeting title");
  assert((await height()) === rest, "the title did not fold again");
  const chips = await page.locator(".chip").allInnerTexts();
  assert(chips.join("|") === "Speaker 1|Speaker 2|Unknown speaker", `chips: ${chips.join(", ")}`);
  assert(fs.readFileSync(fixture, "utf8") === body, "opening the meeting changed the file");
  // The filter works on what the file has, and shows the name.
  await line.locator(".person-btn", { hasText: "Daniel Okafor" }).click();
  await page.locator(".filter-pill", { hasText: "With Daniel Okafor" }).waitFor();
  await page.locator(".row").filter({ hasText: "QA calendar review" }).first().waitFor();
  await page.getByRole("button", { name: "Show all meetings" }).click();
  await page.locator(".filter-pill").waitFor({ state: "detached" });
});
await check("each speaker has a colour, and a rename offers the people of the meeting (D112)", async () => {
  const fixture = path.join(meetingsDir, "2026-11-03-qa-calendar.md");
  const tones = async () => (await page.locator(".chip").evaluateAll((all) => all.map((c) => c.className.match(/tone-\w+/)?.[0]))).join(", ");
  // The UNKNOWN lines speak second and take no colour.
  assert((await tones()) === "tone-1, tone-2, tone-unsure", `chip colours: ${await tones()}`);
  const edge = (name) => page.locator(".chip", { hasText: name }).evaluate((c) => [getComputedStyle(c).borderTopStyle, getComputedStyle(c).cursor, c.title].join(" / "));
  assert((await edge("Speaker 1")) === "solid / pointer / Name this speaker", `chip: ${await edge("Speaker 1")}`);
  await page.locator(".chip", { hasText: "Speaker 1" }).click();
  const choices = page.getByRole("group", { name: "People in this meeting" });
  assert((await choices.getByRole("button").first().innerText()) === "Daniel Okafor", `choices: ${await choices.innerText()}`);
  assert(!(await choices.innerText()).includes("@"), "a choice is an address");
  assert((await page.locator(".popover input:not([type])").inputValue()) === "", "a name was chosen for the user");
  // A click on a person fills the box and moves the focus. It renames nothing.
  const before = fs.readFileSync(fixture, "utf8");
  const renames = () => page.evaluate(() => window.__E2E__.calls.filter((c) => c === "rename_speaker").length);
  const calls = await renames();
  const state = () => page.evaluate(() => `${document.querySelector(".popover input:not([type])")?.value} / ${document.activeElement?.textContent}`);
  await choices.getByRole("button", { name: "Daniel Okafor" }).click();
  assert((await state()) === "Daniel Okafor / Rename everywhere", `after a click: ${await state()}`);
  // The same with the keyboard: Return on a person must not go on to the confirm.
  await page.locator(".popover input:not([type])").fill("");
  await choices.getByRole("button", { name: "Daniel Okafor" }).focus();
  await page.keyboard.press("Enter");
  assert((await state()) === "Daniel Okafor / Rename everywhere", `after Return: ${await state()}`);
  await page.waitForTimeout(500);
  assert((await renames()) === calls && fs.readFileSync(fixture, "utf8") === before, "a choice renamed before the confirm");
  await page.keyboard.press("Enter");
  await page.locator(".chip", { hasText: "Daniel Okafor" }).waitFor({ timeout: 8000 });
  assert((await renames()) === calls + 1 && fs.readFileSync(fixture, "utf8").includes("[Daniel Okafor 0:00] One."), "the confirm did not rename");
  assert((await tones()) === "tone-1, tone-2, tone-unsure", `the rename moved a colour: ${await tones()}`);
});
await check("a click on the empty paper below the notes puts the caret at their end (D112)", async () => {
  const fixture = path.join(meetingsDir, "2026-11-03-qa-calendar.md");
  const notes = page.getByLabel("Your notes");
  await notes.fill("first line");
  await notes.evaluate((e) => (e.setSelectionRange(0, 0), e.blur()));
  const box = await notes.boundingBox();
  const col = await page.locator(".notes-col").boundingBox();
  // Well below the last ruled line, above the Ask bar.
  await page.mouse.click(col.x + 120, Math.min(box.y + box.height + 90, col.y + col.height - 90));
  await page.keyboard.type(", and more");
  await page.locator(".save-state", { hasText: "Saved" }).waitFor({ timeout: 8000 });
  assert(fs.readFileSync(fixture, "utf8").includes("first line, and more"), "the text did not go to the end of the notes");
});
await check("rename the meeting from its title", async () => {
  await page.locator(".row").filter({ hasText: "QA launch sync" }).first().click();
  const title = page.getByLabel("Meeting title");
  await title.click();
  await page.keyboard.press(SELECT_ALL);
  await page.keyboard.type("QA launch sync, renamed");
  await page.keyboard.press("Enter");
  await page.locator(".row-title", { hasText: "QA launch sync, renamed" }).waitFor({ timeout: 5000 });
  assert(/^title: QA launch sync, renamed$/m.test(fs.readFileSync(mdPath, "utf8")), "frontmatter title not updated");
});
await check("a silent recording explains itself", async () => {
  const silent = path.join(base, "silence.wav");
  const wav = Buffer.alloc(44 + 16000 * 2 * 6);
  wav.write("RIFF", 0); wav.writeUInt32LE(36 + 16000 * 12, 4); wav.write("WAVEfmt ", 8); wav.writeUInt32LE(16, 16);
  wav.writeUInt16LE(1, 20); wav.writeUInt16LE(1, 22); wav.writeUInt32LE(16000, 24); wav.writeUInt32LE(32000, 28);
  wav.writeUInt16LE(2, 32); wav.writeUInt16LE(16, 34); wav.write("data", 36); wav.writeUInt32LE(16000 * 12, 40);
  fs.writeFileSync(silent, wav);
  dev("queue", silent, "QA silent");
  await page.locator(".row").filter({ hasText: "QA silent" }).first().waitFor({ timeout: 60000 });
  await page.locator(".row-job").waitFor({ state: "detached", timeout: 60000 });
  await page.locator(".row").filter({ hasText: "QA silent" }).first().click();
  // Fast can write a few words of its own prompt for silence (fixed in core v0.35, #1430).
  const f = meetingFiles().find((x) => x.includes("qa-silent"));
  if (fast && !/^status: no-speech$/m.test(readMeeting(f))) return console.log("     Fast wrote words for silence, so the notice is not checked");
  await page.getByText("No speech was detected in this recording.").waitFor({ timeout: 5000 });
  const md = fs.readFileSync(path.join(meetingsDir, meetingFiles().find((x) => x.includes("qa-silent"))), "utf8");
  assert(/^status: no-speech$/m.test(md) && /^title: QA silent$/m.test(md), "a silent meeting with a typed title lost it or its status (D91)");
});

await check("switching meetings right after typing still saves the notes", async () => {
  await page.locator(".row").filter({ hasText: "QA follow-up" }).first().click();
  await page.getByLabel("Your notes").click();
  await page.keyboard.press(TO_END);
  await page.keyboard.type("\nquick switch note");
  await page.locator(".row").filter({ hasText: "QA launch sync" }).first().click();
  await page.waitForTimeout(1500);
  const f = meetingFiles().find((x) => x.includes("qa-follow-up"));
  assert(fs.readFileSync(path.join(meetingsDir, f), "utf8").includes("quick switch note"), "edit lost on quick switch");
});
if (simulate) {
  await check("leaving and returning to a recording keeps its notes", async () => {
    await page.getByRole("button", { name: "More recording options" }).click();
    await page.getByRole("menuitem", { name: /In person/ }).click();
    await page.locator(".page-live").waitFor({ timeout: 10000 });
    await page.getByLabel("Your notes").click();
    await page.keyboard.type("- kept across navigation");
    await page.locator(".row").filter({ hasText: "QA follow-up" }).first().click();
    await page.waitForTimeout(800);
    await page.locator(".row-live").click();
    assert((await page.getByLabel("Your notes").inputValue()).includes("kept across navigation"), "live notes wiped on return");
    assert((await page.locator(".live-speaker").count()) === 0, "in-person recording shows You/Them");
    await page.getByLabel("Meeting title").fill("QA in person");
    await page.waitForTimeout(8000); // a first sentence of speech
    await page.getByRole("button", { name: "Stop" }).click();
    await page.locator(".turn").first().waitFor({ timeout: 180000 });
    for (let i = 0; i < 240 && !fileTitled("QA in person"); i++) await page.waitForTimeout(500); // the title lands when the job is ready
    const f = fileTitled("QA in person");
    assert(f && fs.readFileSync(path.join(meetingsDir, f), "utf8").includes("- kept across navigation"), "notes missing in saved file");
  });
}

// ---------------------------------------------------------------- a side that is not recorded (D117)
/** A 16 kHz mono WAV of these samples. */
function writeWav(file, samples) {
  const wav = Buffer.alloc(44 + samples.length * 2);
  wav.write("RIFF", 0); wav.writeUInt32LE(36 + samples.length * 2, 4); wav.write("WAVEfmt ", 8); wav.writeUInt32LE(16, 16);
  wav.writeUInt16LE(1, 20); wav.writeUInt16LE(1, 22); wav.writeUInt32LE(16000, 24); wav.writeUInt32LE(32000, 28);
  wav.writeUInt16LE(2, 32); wav.writeUInt16LE(16, 34); wav.write("data", 36); wav.writeUInt32LE(samples.length * 2, 40);
  samples.forEach((s, i) => wav.writeInt16LE(s, 44 + i * 2));
  fs.writeFileSync(file, wav);
}
/** A call of `secs` seconds. The other side speaks. Your side is a quiet room, which is never
 * exact zeros, but for the seconds in `dead`, where the microphone gives exact zeros. */
function writeCallWithSilentPart(file, speech, secs, dead) {
  const src = fs.readFileSync(speech);
  const data = src.indexOf("data") + 8;
  const spoken = Math.floor((src.length - data) / 2);
  const system = Array.from({ length: secs * 16000 }, (_, i) => (i < spoken ? src.readInt16LE(data + i * 2) : 0));
  const voice = system.map((_, i) => (dead.some(([from, to]) => i >= from * 16000 && i < to * 16000) ? 0 : i % 2 ? 1 : -1));
  writeWav(file, system.map((s, i) => Math.max(-32768, Math.min(32767, s + voice[i]))));
  writeWav(file.replace(/\.wav$/, ".voice.wav"), voice);
  writeWav(file.replace(/\.wav$/, ".system.wav"), system);
}
if (simulate) {
  await check("a silent part of your side is said while recording and on the meeting (D117)", async () => {
    const source = path.join(base, "silent-part.wav");
    // The microphone goes away from 8 s to 24 s, and core says so in its log. From 28 s to
    // 37 s it works and gives zeros, as with a noise gate: that is no loss (D138).
    writeCallWithSilentPart(source, audio, 60, [[8, 24], [28, 37]]);
    const voice = path.join(marginHome, "state", "current.voice.wav");
    const recorded = async (secs) => {
      const deadline = Date.now() + 60000;
      while (!fs.existsSync(voice) || fs.statSync(voice).size < 44 + secs * 32000) {
        assert(Date.now() < deadline, `the recording did not get to ${secs} s`);
        await page.waitForTimeout(100);
      }
    };
    const coreSays = (entry) => {
      const log = path.join(marginHome, "state", "logs", "minutes.log");
      fs.mkdirSync(path.dirname(log), { recursive: true });
      fs.appendFileSync(log, JSON.stringify({ ts: new Date().toISOString(), level: "warn", message: "e2e", ...entry }) + "\n");
    };
    const marker = path.join(marginHome, "e2e-capture-source");
    fs.writeFileSync(marker, source);
    try {
      const since = Math.max(0, ...(await bridgeEvents()).map((e) => e.seq));
      await page.keyboard.press(`${ON.mod}+Shift+R`);
      await page.locator(".page-live").waitFor({ timeout: 10000 });
      await page.getByLabel("Meeting title").fill("QA silent part");
      const warning = page.locator(".page-live .callout-error");
      await recorded(8.5);
      const from = new Date(Date.now() - 500).toISOString();
      coreSays({ step: "microphone_lost" });
      await warning.filter({ hasText: /Your side is not recorded since 0:0[78]\./ }).waitFor({ timeout: 45000 });
      await page.locator(".side-level.is-lost", { hasText: "You" }).waitFor();
      await page.screenshot({ path: path.join(out, "warning-live.png"), animations: "disabled" });
      await recorded(24);
      coreSays({ step: "microphone_opened" });
      coreSays({ step: "recording_part_lost", side: "microphone", from, to: new Date().toISOString(), seconds: 16, stand_in: null });
      await page.locator(".capture-note", { hasText: /Your side is recorded again from 0:2[34]\./ }).waitFor({ timeout: 45000 });
      await warning.waitFor({ state: "detached" });
      await recorded(36.5);
      assert((await warning.count()) === 0, "a microphone that is only silent got a warning");
      const notes = (await bridgeEvents()).filter((e) => e.seq > since && e.event === "notify" && /not recorded/.test(e.payload.title));
      assert(notes.length === 1, `${notes.length} notifications: ${notes.map((e) => e.payload.body).join(" | ")}`);
      await page.getByRole("button", { name: "Stop" }).click();
      const deadline = Date.now() + 180000;
      while (!fileTitled("QA silent part") || (await page.locator(".row-job").count()) > 0) {
        assert(Date.now() < deadline, "the meeting with a silent part did not finish");
        await page.waitForTimeout(500);
      }
      await page.locator(".row").filter({ hasText: "QA silent part" }).first().click();
      await page.locator(".missing-line", { hasText: /^Your side is missing from 0:0[78] to 0:2[345]\.$/ }).waitFor({ timeout: 10000 });
      await page.locator(".turn-missing", { hasText: "Your side is missing" }).waitFor();
      // What is missing and what the transcript holds are one text, and it shows once (D129).
      const notice = (await page.locator(".callout, .quiet-note.missing-line").allInnerTexts()).join(" | ").trim();
      assert(/^Your side is missing from 0:0[78] to 0:2[345]\. The transcript has the other side of this call only\.$/.test(notice), `the top of the meeting says: ${notice}`);
    } finally {
      fs.rmSync(marker, { force: true });
    }
  });
}

// ---------------------------------------------------------------- search
await check("search finds a meeting by transcript text", async () => {
  await page.getByLabel("Search meetings").fill("legal review");
  await page.locator(".row-hit").first().waitFor({ timeout: 5000 });
  assert((await page.locator(".row-hit").first().innerText()).toLowerCase().includes("legal review"), "hit excerpt wrong");
});
await check("search with a typo shows the meeting and the spelling it used (D79, D93)", async () => {
  // The fixture says "legal review". "legl" is one edit from "legal" and in no meeting.
  await page.getByLabel("Search meetings").fill("legl review");
  await page.getByText("Showing results for “legal review”").waitFor({ timeout: 5000 });
  await page.locator(".row-hit").first().waitFor({ timeout: 5000 });
  assert((await page.locator(".row-hit").first().innerText()).toLowerCase().includes("legal review"), "hit excerpt wrong");
  // Typing the word right again shows no correction line.
  await page.getByLabel("Search meetings").fill("legal review");
  await page.locator(".search-corrected").waitFor({ state: "detached", timeout: 5000 });
  await page.locator(".row-hit").first().waitFor({ timeout: 5000 });
});
await check("search with no match says so, and shows no correction", async () => {
  await page.getByLabel("Search meetings").fill("zebra unicorn");
  await page.getByText(/No meetings mention/).waitFor();
  assert((await page.locator(".search-corrected").count()) === 0, "a correction shows for a word that is in no meeting");
  await page.getByLabel("Search meetings").press("Escape");
  await page.locator(".row").filter({ hasText: "QA launch sync" }).first().waitFor();
});

// ---------------------------------------------------------------- summaries
if (summaries !== "none") {
  await check(`summaries via ${summaries}`, async () => {
    if (summaries === "fake-ollama") {
      const cfgPath = path.join(marginHome, "config.toml");
      fs.writeFileSync(cfgPath, fs.readFileSync(cfgPath, "utf8").replace(/^ollama_url = .*$/m, `ollama_url = "http://127.0.0.1:${port.ollama}"`));
    }
    await openSettings("Summaries");
    const label = new RegExp(`Ollama, on this ${ON.device}`);
    await page.getByRole("radio", { name: label }).click();
    await page.waitForTimeout(500);
    await closeSettings();
    await page.locator(".row").filter({ hasText: "QA launch sync" }).first().click();
    await button("Summarize").click();
    await page.locator(".toast").filter({ hasText: /Summary added|Summary failed|returned nothing/ }).waitFor({ timeout: 300000 });
    const toast = await page.locator(".toast").innerText();
    assert(toast.includes("Summary added"), toast);
    await page.locator(".eyebrow", { hasText: "Summary" }).waitFor();
    const md = fs.readFileSync(mdPath, "utf8");
    assert(md.includes("## Summary"), "no summary in file");
    assert(md.includes("- decided: ship Fast by default"), "summarizing lost the user's notes");
    assert(/\[Priya \d+:\d\d\]/.test(md), "summarizing lost the rename");
  });
  await check("a summary's own checklist can be ticked", async () => {
    await page.getByRole("checkbox", { name: /Build the settings screen/ }).click();
    await page.waitForTimeout(800);
    assert(fs.readFileSync(mdPath, "utf8").includes("- [x] Build the settings screen"), "checklist box not ticked");
  });
  await check("summarize again replaces the summary and keeps notes", async () => {
    await page.getByRole("button", { name: "Summarize again" }).click();
    await page.locator(".toast").filter({ hasText: /Summary updated|failed|nothing/ }).waitFor({ timeout: 300000 });
    assert((await page.locator(".toast").innerText()).includes("Summary updated"), await page.locator(".toast").innerText());
    const md = fs.readFileSync(mdPath, "utf8");
    assert((md.match(/^## Summary$/gm) || []).length === 1, "summary duplicated");
    assert(md.includes("- decided: ship Fast by default") && /\[Priya \d+:\d\d\]/.test(md), "summarizing again lost notes or names");
    const asked = fs.readFileSync(path.join(out, "ollama-requests.log"), "utf8").trim().split("\n").length;
    assert(asked >= 2, `ollama asked ${asked} times`);
  });
  await check("a failed Summarize leaves no \"Summarizing…\" behind", async () => {
    const fail = path.join(out, "ollama-requests.log.fail");
    fs.writeFileSync(fail, "");
    try {
      await page.getByRole("button", { name: "Summarize again" }).click();
      await page.locator(".toast").filter({ hasText: /Ollama didn't finish|failed|nothing/ }).waitFor({ timeout: 120000 });
    } finally {
      fs.rmSync(fail, { force: true });
    }
    await page.getByRole("button", { name: "Summarize again" }).waitFor({ timeout: 5000 });
    assert(!(await page.getByText("Summarizing…").isVisible()), "Summarizing… stayed after the failure");
    assert(!(await page.locator(".writing-summary").isVisible()), "Writing the summary stayed after the failure");
  });
  await check("a new meeting opens first, then gets its summary by itself", async () => {
    // The stand-in Ollama answers slowly now, so the order is visible: the meeting is ready
    // without a summary, shows that one is being written, then gets it (D40).
    const slow = path.join(out, "ollama-requests.log.slow");
    fs.writeFileSync(slow, "");
    try {
      dev("queue", audio, "QA auto summary");
      await page.locator(".row").filter({ hasText: "QA auto summary" }).first().waitFor({ timeout: 120000 });
      await page.locator(".row-job").waitFor({ state: "detached", timeout: 120000 });
      await page.locator(".row").filter({ hasText: "QA auto summary" }).first().click();
      const file = path.join(meetingsDir, meetingFiles().find((x) => x.includes("qa-auto-summary")));
      assert(!fs.readFileSync(file, "utf8").includes("## Summary"), "the summary was written before the meeting was ready");
      await page.locator(".writing-summary").waitFor({ timeout: 5000 });
      await page.screenshot({ path: path.join(out, "writing-summary.png") });
    } finally {
      fs.rmSync(slow, { force: true });
    }
    await page.locator(".eyebrow", { hasText: "Summary" }).waitFor({ timeout: 120000 });
    await page.locator(".writing-summary").waitFor({ state: "detached", timeout: 5000 });
    assert(fs.readFileSync(path.join(meetingsDir, meetingFiles().find((x) => x.includes("qa-auto-summary"))), "utf8").includes("## Summary"), "no summary in the file");
  });
  await check("an untitled meeting gets its title from the summary, and keeps its file name (D59)", async () => {
    const before = new Set(meetingFiles());
    dev("queue", audio);
    let file = null;
    for (let i = 0; i < 240 && !file; i++) {
      await page.waitForTimeout(500);
      file = meetingFiles().find((x) => !before.has(x));
    }
    assert(file, "no file for the untitled meeting");
    const title = () => (fs.readFileSync(path.join(meetingsDir, file), "utf8").match(/^title: (.*)$/m) || [])[1];
    const fallback = title();
    let now = fallback;
    for (let i = 0; i < 240 && now === fallback; i++) {
      await page.waitForTimeout(500);
      now = title();
    }
    // The stand-in Ollama answers every prompt with its summary, whose first line is this.
    assert(now === "The team reviewed the onboarding launch plan", `title: ${fallback} -> ${now}`);
    assert(fs.existsSync(path.join(meetingsDir, file)), "the file was renamed");
    await page.locator(".row").filter({ hasText: "The team reviewed the onboarding launch plan" }).first().waitFor({ timeout: 10000 });
  });
  await check("Summarize again never renames a meeting, even one named from its opening words (D92)", async () => {
    const file = meetingFiles().find((x) => fs.readFileSync(path.join(meetingsDir, x), "utf8").includes("title: The team reviewed the onboarding launch plan"));
    assert(file, "no meeting named from its summary");
    const md = path.join(meetingsDir, file);
    // A title that reads like core's: the opening words of the transcript.
    const opening = (fs.readFileSync(md, "utf8").match(/^\[[^\]]+\] (.+)$/m) || [])[1]?.split(/\s+/).slice(0, 4).join(" ");
    assert(opening && opening.split(" ").length >= 2, `no opening words: ${opening}`);
    await page.locator(".row").filter({ hasText: "The team reviewed the onboarding launch plan" }).first().click();
    const titleBox = page.getByLabel("Meeting title");
    await titleBox.fill(opening);
    await titleBox.press("Enter");
    await page.locator(".row-title", { hasText: opening }).first().waitFor({ timeout: 5000 });
    await button("Summarize again").click();
    await page.locator(".toast").filter({ hasText: /Summary updated|failed|nothing/ }).waitFor({ timeout: 120000 });
    const now = (fs.readFileSync(md, "utf8").match(/^title: (.*)$/m) || [])[1];
    assert(now?.replace(/^"|"$/g, "") === opening, `Summarize again renamed "${opening}" to "${now}"`);
  });
}

// ---------------------------------------------------------------- settings parity
const cfgText = () => fs.readFileSync(path.join(marginHome, "config.toml"), "utf8");
const inSection = (section, line) => new RegExp(`^\\[${section}\\]\\n(?:[^\\[].*\\n)*?${line}$`, "m").test(cfgText());
const loginPlist = path.join(home, "Library/LaunchAgents/com.akashmishra.margin.login.plist");
const settled = () => page.waitForTimeout(700); // saves are queued; let the last one land
const toggle = (name) => page.getByRole("switch", { name });
// A Windows build folder does not update itself, so it has no Updates section (D66).
const SECTIONS = ["General", "Recording", "Calendar", "Phone recordings", "Transcription", "Summaries", "Knowledge", "Voices", "Permissions", "Integrations", "Updates", "About", "Start over"].filter((s) => !(windows && s === "Updates"));
// One screenshot per section, plus one scrolled to the end when the section is taller than the window.
const shootSections = async (name) => {
  for (const label of SECTIONS) {
    await goSection(label);
    const slug = label.toLowerCase().replace(/ /g, "-");
    await page.screenshot({ path: path.join(out, `${name}-${slug}.png`), animations: "disabled" });
    const [h, vh] = await settingsPage().evaluate((el) => [el.scrollHeight, el.clientHeight]);
    if (h > vh + 4) {
      await settingsPage().evaluate((el) => el.scrollTo(0, el.scrollHeight));
      await page.screenshot({ path: path.join(out, `${name}-${slug}-end.png`), animations: "disabled" });
    }
  }
};
const current = async () => (await settingsNav().locator('[aria-current="page"]').textContent()).trim();
const focusedText = () => page.evaluate(() => document.activeElement?.textContent?.trim());
let openTitle = "";

await check("settings: a page with a section nav, opened with ⌘,", async () => {
  await page.locator(".row").filter({ hasText: "QA launch sync" }).first().click();
  await page.getByLabel("Meeting title").waitFor();
  openTitle = await page.getByLabel("Meeting title").inputValue();
  await page.keyboard.press(`${ON.mod}+Comma`);
  await settingsPage().waitFor();
  // It reopens the section used last (Summaries, if the summary checks ran), as System Settings does.
  assert((await current()) === (summaries === "none" ? "General" : "Summaries"), `current section: ${await current()}`);
  assert(!(await page.getByRole("navigation", { name: "Meetings" }).isVisible()), "meeting list still showing next to Settings");
  assert((await page.getByRole("button", { name: "Settings", exact: true }).getAttribute("aria-pressed")) === "true", "gear not shown as pressed");
  await goSection("Recording");
  assert((await current()) === "Recording", "nav did not follow the section");
  assert((await settingsNav().locator('[aria-current="page"]').count()) === 1, "more than one current section");
});
await check("settings: arrow keys move through the sections, Return opens one", async () => {
  await settingsNav().getByRole("button", { name: "Recording", exact: true }).focus();
  await page.keyboard.press("ArrowDown");
  assert((await focusedText()) === "Calendar", `ArrowDown moved focus to ${await focusedText()}`);
  assert((await current()) === "Recording", "ArrowDown opened a section");
  await page.keyboard.press("Enter");
  await settingsPage().getByRole("heading", { level: 1, name: "Calendar" }).waitFor();
  await page.keyboard.press("End");
  assert((await focusedText()) === "Start over", `End moved focus to ${await focusedText()}`);
});
await check("settings: Back returns to the meeting you had open", async () => {
  await closeSettings();
  assert((await page.getByLabel("Meeting title").inputValue()) === openTitle, "the meeting is not open after Back");
  assert(await page.locator(".row.selected").filter({ hasText: openTitle }).isVisible(), "sidebar selection lost");
  // ⌘, again opens the section you were on.
  await page.keyboard.press(`${ON.mod}+Comma`);
  await settingsPage().getByRole("heading", { level: 1, name: "Calendar" }).waitFor();
  await closeSettings();
});
missing = nothing;
await check("settings: Esc leaves, and a name typed just before is saved", async () => {
  await openSettings("General");
  await page.getByLabel("Name in transcripts").fill("Maya Escape");
  await page.keyboard.press("Escape");
  await settingsPage().waitFor({ state: "detached" });
  await settled();
  assert(fs.readFileSync(path.join(marginHome, "config.toml"), "utf8").includes('name = "Maya Escape"'), "name typed before Esc not saved");
  await openSettings("General");
  await page.getByLabel("Name in transcripts").fill("Maya Chen");
  await page.keyboard.press("Enter");
  await settled();
  assert(fs.readFileSync(path.join(marginHome, "config.toml"), "utf8").includes('name = "Maya Chen"'), "Return did not save the name");
  assert(await settingsPage().isVisible(), "Return left Settings");
  await closeSettings();
});
await check("a permission error links to Settings → Permissions", async () => {
  await page.evaluate(() => window.__E2E__.emit("error-toast", "Margin can't use the microphone. Allow it in System Settings → Privacy & Security → Microphone, then try again."));
  await page.locator(".toast").getByRole("button", { name: "Open Permissions" }).click();
  await settingsPage().getByRole("heading", { level: 1, name: "Permissions" }).waitFor();
  assert((await current()) === "Permissions", "nav not on Permissions");
  // The title holds the state badge too ("Allowed") when macOS already allows the host.
  await settingsPage().locator(".perm-title", { hasText: "Microphone" }).waitFor();
  if (!windows) await settingsPage().locator(".perm-title", { hasText: "System audio" }).waitFor();
  await closeSettings();
});
await check("the menu bar's open-settings event opens Settings", async () => {
  await page.evaluate(() => window.__E2E__.emit("open-settings", null));
  await settingsPage().waitFor();
  assert((await current()) === "Permissions", `opened on ${await current()}, not the last section`);
  await closeSettings();
});
await check("settings: About shows the app and minutes-core versions", async () => {
  await openSettings("About");
  const text = await settingsPage().innerText();
  assert(/Version\s+\d+\.\d+\.\d+/.test(text), `no app version: ${text}`);
  assert(/minutes-core[\s\S]*\bv?\d+\.\d+\.\d+/.test(text), `no minutes-core version: ${text.replace(/\n/g, " | ")}`);
  await closeSettings();
});
await check("settings: new choices start at calm defaults", async () => {
  const value = (label) => page.getByLabel(label, { exact: true }).inputValue();
  await openSettings("General");
  assert((await value("Keep audio")) === "0", "audio is not kept forever");
  assert(!(await toggle(ON.login).isChecked()), "open at login on");
  await goSection("Recording");
  assert((await value("Microphone")) === "", "microphone is not the system default");
  assert((await value("Stop after silence")) === "30", "silence limit is not 30 minutes");
  assert(await toggle(/Suggest recording when a call starts/).isChecked(), "call suggestions off");
  await goSection("Transcription");
  assert((await value("Language spoken in meetings")) === "auto", "language is not auto-detect");
  assert(await toggle(/Tell speakers apart/).isChecked(), "speaker separation off");
  // Better needs a 32 MB download, so the e2e pass only reads the choice (D72).
  assert((await value("Speaker model")) === "legacy", "the speaker model is not Standard");
  const speakerChoices = await page.getByLabel("Speaker model", { exact: true }).locator("option").allInnerTexts();
  assert(speakerChoices.join("|") === "Standard (faster)|Better (slower)", `speaker model choices: ${speakerChoices}`);
  assert(await toggle(/Transcribe during the meeting/).isChecked(), "rolling transcription off for Balanced");
  await shootSections("settings");
  await goSection("Transcription");
});
await check("settings: transcribing during the meeting can be turned off", async () => {
  const prefsFile = path.join(marginHome, "prefs.json");
  const rollingOff = () => JSON.parse(fs.readFileSync(prefsFile, "utf8")).no_rolling_transcription === true;
  await toggle(/Transcribe during the meeting/).uncheck();
  await settled();
  assert(rollingOff(), "switch off not saved");
  await closeSettings();
  await openSettings("Transcription");
  assert(!(await toggle(/Transcribe during the meeting/).isChecked()), "switch off not kept");
  await toggle(/Transcribe during the meeting/).check();
  await settled();
  assert(!rollingOff(), "switch on not saved");
});
await check("settings: language, microphone and silence limit are saved for core", async () => {
  await page.getByLabel("Language spoken in meetings").selectOption("en");
  await goSection("Recording");
  const mic = (await page.getByLabel("Microphone", { exact: true }).locator("option").allInnerTexts()).find((m) => m !== "System default");
  if (mic) await page.getByLabel("Microphone", { exact: true }).selectOption({ label: mic });
  await page.getByLabel("Stop after silence").selectOption("15");
  await settled();
  assert(inSection("transcription", 'language = "en"'), "transcription.language not written");
  assert(inSection("recording", "silence_auto_stop_secs = 900"), "silence limit not written");
  // The name can have characters with a meaning in a pattern, such as "Headset (USB)".
  if (mic) assert(inSection("recording", `device = "${mic.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}"`), "microphone not written");
  await closeSettings();
  await openSettings("Transcription");
  assert((await page.getByLabel("Language spoken in meetings").inputValue()) === "en", "language not kept");
  await goSection("Recording");
  assert((await page.getByLabel("Stop after silence").inputValue()) === "15", "silence limit not kept");
  // Back to the default so nothing below depends on this Mac's hardware.
  await page.getByLabel("Microphone", { exact: true }).selectOption("");
  await settled();
  assert(!/^device = /m.test(cfgText()), "system default not restored");
});
await check("settings: names to spell right go to core's vocabulary", async () => {
  await goSection("Transcription");
  const box = page.getByLabel("Names and words to spell right");
  await box.fill("Priya Raman\nKubernetes\npriya raman");
  await box.blur();
  await settled();
  const voc = fs.readFileSync(path.join(marginHome, "state/vocabulary.toml"), "utf8");
  assert(voc.includes('canonical = "Priya Raman"') && voc.includes('canonical = "Kubernetes"'), "terms missing:\n" + voc);
  assert(voc.match(/Priya Raman/gi).length === 1, "duplicate term kept");
  assert(voc.includes('source = "manual"'), "terms not marked as yours");
});
const loginItemThere = () => (windows ? reg("query", RUN, "/v", RUN_VALUE) !== "" : fs.existsSync(loginPlist));
await check("settings: open at login adds and removes a login item", async () => {
  await goSection("General");
  const sw = toggle(ON.login);
  await sw.check();
  await settled();
  assert(loginItemThere(), "no login item written");
  if (windows) {
    const value = reg("query", RUN, "/v", RUN_VALUE);
    assert(value.toLowerCase().includes(`"${bin.toLowerCase()}" --at-login`), `the Run value is ${value.trim()}`);
  } else {
    execFileSync("/usr/bin/plutil", ["-lint", loginPlist]);
    assert(fs.readFileSync(loginPlist, "utf8").includes("<string>--at-login</string>"), "LaunchAgent lacks --at-login");
  }
  await sw.uncheck();
  await settled();
  assert(!loginItemThere(), "login item not removed");
  await sw.check(); // left on: Reset must turn it off
  await settled();
});
if (windows) {
  await check("settings: open at login shows that Windows has it turned off", async () => {
    // What Task Manager writes when the person turns the entry off.
    reg("add", APPROVED, "/v", RUN_VALUE, "/t", "REG_BINARY", "/d", "030000000000000000000000", "/f");
    const sw = toggle(ON.login);
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await page.getByText("Windows has this turned off.").waitFor({ timeout: 5000 });
    assert(!(await sw.isChecked()), "the switch is on");
    assert(await sw.isDisabled(), "the switch is not disabled");
    reg("delete", APPROVED, "/v", RUN_VALUE, "/f");
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await page.getByText("Windows has this turned off.").waitFor({ state: "detached", timeout: 5000 });
    assert(await sw.isChecked(), "the switch did not come back");
  });
}
await check("settings: hiding from screen sharing is off, and the switch reaches the windows", async () => {
  // The bridge has no windows. It queues the request that the app sends to its windows.
  const asked = async () => (await bridgeEvents()).filter((e) => e.event === "__screen-share-refresh").map((e) => e.payload);
  await goSection("General");
  const sw = toggle(new RegExp(`Hide ${ON.app} from screen sharing`));
  assert(!(await sw.isChecked()), "switch is on by default");
  assert(inSection("privacy", "hide_from_screen_share = false"), "privacy.hide_from_screen_share not false by default");
  const before = (await asked()).length;
  await sw.check();
  await settled();
  assert(inSection("privacy", "hide_from_screen_share = true"), "privacy.hide_from_screen_share not true");
  await closeSettings();
  await openSettings("General");
  assert(await toggle(new RegExp(`Hide ${ON.app} from screen sharing`)).isChecked(), "switch on not kept");
  await toggle(new RegExp(`Hide ${ON.app} from screen sharing`)).uncheck();
  await settled();
  assert(inSection("privacy", "hide_from_screen_share = false"), "privacy.hide_from_screen_share not false again");
  const sent = (await asked()).slice(before);
  assert(JSON.stringify(sent) === "[true,false]", `windows not told: ${JSON.stringify(sent)}`);
});
await check("settings: a refused text box keeps its text and says why (D111)", async () => {
  await openSettings("Transcription");
  // The backend refuses few texts, so the page gets one refusal from here.
  await page.evaluate(() => {
    const tauri = window.__TAURI_INTERNALS__;
    const real = tauri.invoke;
    tauri.invoke = async (cmd, args) => {
      if (cmd !== "save_settings") return real.call(tauri, cmd, args);
      tauri.invoke = real;
      throw "Couldn't save the word list: no space.";
    };
  });
  const box = page.getByLabel("Names and words to spell right");
  const before = await box.inputValue();
  await box.fill("Kubernetes, refused");
  await box.blur();
  await page.locator(".set-error", { hasText: "Not saved: Couldn't save the word list" }).waitFor({ timeout: 5000 });
  assert((await box.inputValue()) === "Kubernetes, refused" && (await box.getAttribute("aria-invalid")) === "true", "the refused text is gone or not marked");
  const [toast, heading] = [await page.locator(".toast").boundingBox(), await box.boundingBox()];
  assert(toast.y < 120 && toast.y + toast.height < heading.y, `the toast covers the page at y ${toast.y}`);
  await box.fill(before);
  assert((await box.getAttribute("aria-invalid")) === null, "the mark stays after an edit");
  await box.blur();
});
await check("settings: the calendar has its own page, and the switch works without the calendars of the Mac (D118)", async () => {
  await openSettings("Calendar");
  const calendar = toggle(/Start notes from my calendar/);
  await calendar.waitFor();
  if (await calendar.isChecked()) await calendar.click();
  await settingsPage().getByText("Add a calendar", { exact: true }).waitFor({ state: "detached" });
  await calendar.click();
  await settingsPage().getByText("Add a calendar", { exact: true }).waitFor();
  assert(inSection("calendar", "enabled = false") && inSection("calendar", "use_event_title_for_meeting_title = true"), "core reads the calendar itself, or does not take the title");
  await calendar.click();
  await settingsPage().getByText("Add a calendar", { exact: true }).waitFor({ state: "detached" });
});
// A stand-in for a call app, with a name that only the sandbox config lists. With Zoom's
// name, a Margin that the owner has open sees it too, and tells them that Zoom looks
// active.
const callApp = "margin-e2e-call";
const callProgram = path.join(base, "bin", windows ? `${callApp}.exe` : callApp);
// Windows finds it by its open microphone. macOS reads it from the list, by its file name.
const startCallApp = () => {
  if (!windows) {
    inCall(callProgram);
    return { kill: noCall };
  }
  // One minute is more than the check needs.
  const fake = spawn(callProgram, ["60"], { stdio: ["ignore", "ignore", "pipe"] });
  fake.stderr.on("data", (d) => (fake.why = `${fake.why ?? ""}${d}`.trim()));
  procs.push(fake);
  return fake;
};
const noMicrophone = windows && JSON.parse(dev("calls")).microphones === 0;
const callCheck = noMicrophone
  ? async (name) => {
      skipped.push(name);
      console.log(`skip    ${name} (no microphone)`);
    }
  : check;
await callCheck("settings: call suggestions follow the switch", async () => {
  fs.mkdirSync(path.dirname(callProgram), { recursive: true });
  fs.rmSync(callProgram, { force: true });
  if (windows) compileStandIn(callProgram, "mic-user.rs");
  await goSection("Recording");
  await toggle(/Suggest recording when a call starts/).uncheck();
  await settled();
  assert(inSection("call_detection", "enabled = false"), "call_detection.enabled not false");
  await closeSettings();
  const cfgPath = path.join(marginHome, "config.toml");
  const listed = path.basename(callProgram);
  const withApp = cfgText().replace(/(\[call_detection\][^[]*?)^apps = \[[^\]]*\]$/m, `$1apps = ["${listed}"]`);
  assert(withApp.includes(`apps = ["${listed}"]`), "no call_detection.apps line in the config");
  fs.writeFileSync(cfgPath, withApp);
  const fake = startCallApp();
  await page.waitForTimeout(12000); // the call detector looks every 5 s
  assert((await page.locator(".call-banner").count()) === 0, "banner shown while switched off");
  await openSettings("Recording");
  await toggle(/Suggest recording when a call starts/).check();
  await settled();
  await closeSettings();
  const banner = page.locator(".call-banner", { hasText: `${callApp} looks active` });
  await banner.waitFor({ timeout: 20000 }).catch((e) => {
    fake.kill();
    // Another program can take the microphone away, for example a test with a headset.
    throw new Error(fake.why ? `the stand-in for a call: ${fake.why}` : e.message);
  });
  await banner.getByRole("button", { name: "Dismiss" }).click();
  await page.waitForTimeout(12000);
  assert((await banner.count()) === 0, "the same call is offered again after Dismiss");
  fake.kill();
});
await macOnly("settings: a browser with the microphone is not called a call", async () => {
  inCall("com.google.Chrome.helper");
  const banner = page.locator(".call-banner", { hasText: "Your browser is using the microphone." });
  await banner.waitFor({ timeout: 20000 });
  await banner.getByRole("button", { name: "Dismiss" }).click();
  noCall();
});
if (summaries === "fake-ollama") {
  missing = noFollowUp;
  await check("settings: summary language and instructions reach the summarizer", async () => {
    await openSettings("Summaries");
    await page.getByLabel("Summary language").selectOption("French");
    const box = page.getByLabel("Instructions for summaries");
    await box.fill("Start with decisions. Keep each point short.");
    await box.blur();
    await settled();
    assert(inSection("summarization", 'language = "French"'), "summary language not written");
    await closeSettings();
    const log = path.join(out, "ollama-requests.log");
    const seen = fs.readFileSync(log, "utf8").split("\n").filter(Boolean).length;
    await page.locator(".row").filter({ hasText: "QA follow-up" }).first().click();
    await button("Summarize").click();
    await page.locator(".toast").filter({ hasText: /Summary added|failed|returned nothing/ }).waitFor({ timeout: 120000 });
    assert((await page.locator(".toast").innerText()).includes("Summary added"), await page.locator(".toast").innerText());
    const sent = fs.readFileSync(log, "utf8").split("\n").filter(Boolean).slice(seen).map((l) => JSON.parse(l));
    const text = sent.map((r) => `${r.system}\n${r.prompt}`).join("\n");
    assert(text.includes("Start with decisions. Keep each point short."), "instructions not sent");
    assert(text.includes("Always respond in French"), "summary language not sent");
    const md = fs.readFileSync(path.join(meetingsDir, meetingFiles().find((x) => x.includes("qa-follow-up"))), "utf8");
    assert(/^template: meeting$/m.test(md), "meeting not tagged with the template");
    assert(sent.length > 0 && sent.every((r) => r.think === false), "summary requests did not ask Ollama not to think (D69)");
  });
  await check("settings: Answer without thinking first can be turned off (D69)", async () => {
    await openSettings("Summaries");
    await toggle(/Answer without thinking first/).uncheck();
    await settled();
    await closeSettings();
    const log = path.join(out, "ollama-requests.log");
    const lines = () => fs.readFileSync(log, "utf8").split("\n").filter(Boolean);
    const seen = lines().length;
    await page.locator(".row").filter({ hasText: "QA follow-up" }).first().click();
    await button("Summarize").click();
    // The previous check's toast can still be up, so wait for this summary's own requests.
    for (let i = 0; i < 240 && lines().length <= seen; i += 1) await page.waitForTimeout(500);
    await page.locator(".toast").filter({ hasText: /Summary added|Summary updated|failed|returned nothing/ }).waitFor({ timeout: 120000 });
    const sent = lines().slice(seen).map((l) => JSON.parse(l));
    assert(sent.length > 0, "no summary request after the switch was turned off");
    assert(sent.every((r) => r.think == null), "think was still sent with the switch off");
    await openSettings("Summaries");
    await toggle(/Answer without thinking first/).check();
    await settled();
    await closeSettings();
  });
}
missing = nothing;
await check("settings: the Hindi + English model is refused without its file, and nothing changes (D81)", async () => {
  const invoke = async (cmd, args) => (await fetch(`http://127.0.0.1:${port.bridge}/invoke`, { method: "POST", body: JSON.stringify({ cmd, args }) })).json();
  const boot = await invoke("boot", {});
  const before = cfgText();
  const answer = await invoke("save_settings", { settings: { ...boot.value.settings, model: "hinglish" } });
  assert(!answer.ok && /ggml-hinglish\.bin/.test(answer.error) && /no download/.test(answer.error), `answer: ${JSON.stringify(answer)}`);
  assert(cfgText() === before, "a refused model changed config.toml");
  assert(!fs.existsSync(path.join(marginHome, "language-before-hinglish")), "a refused model left a language behind");
});
await check("settings: the Hindi + English file is checked, copied into the models folder, and shown as ready (D204)", async () => {
  const invoke = async (cmd, args) => (await fetch(`http://127.0.0.1:${port.bridge}/invoke`, { method: "POST", body: JSON.stringify({ cmd, args }) })).json();
  await openSettings("Transcription");
  await page.getByText("Not added.").waitFor({ timeout: 5000 });
  const sparse = (name, head, len) => {
    const file = path.join(base, name);
    fs.writeFileSync(file, head);
    fs.truncateSync(file, len);
    return file;
  };
  const wrong = await invoke("add_local_model", { id: "hinglish", path: sparse("wrong.bin", "GGUF", 500_000_000) });
  assert(!wrong.ok && /not a whole whisper model/.test(wrong.error), `answer: ${JSON.stringify(wrong)}`);
  // whisper.cpp's GGML_FILE_MAGIC, little-endian.
  const added = await invoke("add_local_model", { id: "hinglish", path: sparse("hinglish-source.bin", "lmgg", 500_000_000) });
  assert(added.ok && added.value.state === "ready" && fs.existsSync(added.value.dest), `answer: ${JSON.stringify(added)}`);
  await closeSettings();
  await openSettings("Transcription");
  await page.getByText("Ready.", { exact: true }).waitFor({ timeout: 5000 });
  await page.getByRole("button", { name: "Use it" }).waitFor({ timeout: 5000 });
  await closeSettings();
  // Later checks expect no Hindi + English file.
  fs.rmSync(added.value.dest);
});
await check("settings: Knowledge saves the command to run after each meeting (D70)", async () => {
  await openSettings("Knowledge");
  const box = page.getByLabel("Run this command");
  await box.fill("/bin/echo desk-hook");
  await box.blur();
  await settled();
  assert(inSection("hooks", 'post_record = "/bin/echo desk-hook"'), "post_record not written");
  assert(await toggle(/Update the wiki after each meeting/).isDisabled(), "the wiki switch works with no folder");
  await box.fill("");
  await box.blur();
  await settled();
  assert(!/^post_record\s*=/m.test(cfgText()), "an empty command did not turn the hook off");
  await closeSettings();
});
await check("settings: a refused command stays in the box, marked invalid, and is not saved (D75)", async () => {
  await openSettings("Knowledge");
  const box = page.getByLabel("Run this command");
  await box.fill("/no/such/program --run");
  await box.blur();
  await page.locator("#set-post-record-error").waitFor({ timeout: 5000 });
  await settled();
  assert((await box.inputValue()) === "/no/such/program --run", `the box was cleared: "${await box.inputValue()}"`);
  assert((await box.getAttribute("aria-invalid")) === "true", "the box is not marked invalid");
  assert(!/^post_record\s*=/m.test(cfgText()), "a refused command was written");
  await box.fill("/bin/echo desk-hook");
  assert((await box.getAttribute("aria-invalid")) === null, "the mark stays while the text changes");
  await box.blur();
  await settled();
  assert(inSection("hooks", 'post_record = "/bin/echo desk-hook"'), "the corrected command was not saved");
  assert((await page.locator("#set-post-record-error").count()) === 0, "the error stays after a good save");
  await box.fill("");
  await box.blur();
  await settled();
  await closeSettings();
});
await check("settings: a toast shows ~ for the home folder, clears the control that raised it, and a good save removes it", async () => {
  await openSettings("Knowledge");
  const desk = button("Use Margin Desk");
  await desk.click();
  const toast = page.locator(".toast-error");
  await toast.waitFor({ timeout: 5000 });
  const text = await toast.innerText();
  assert(text.includes("~/margin-desk") && !text.includes(home), `desk toast: ${text}`);
  const [t, d] = await Promise.all([toast.boundingBox(), desk.boundingBox()]);
  assert(t.y + t.height <= d.y || d.y + d.height <= t.y, `the toast covers Use Margin Desk: ${JSON.stringify([t, d])}`);
  await page.screenshot({ path: path.join(out, "desk-toast.png") });
  const box = page.getByLabel("Run this command");
  await box.fill("/no/such/program --run");
  await box.blur();
  await page.locator(".toast-error", { hasText: /no\/such|can't find/ }).waitFor({ timeout: 5000 });
  await box.fill("/bin/echo desk-hook");
  await box.blur();
  // An error toast otherwise stays six seconds.
  await page.locator(".toast").waitFor({ state: "detached", timeout: 3500 });
  await box.fill("");
  await box.blur();
  await settled();
  await closeSettings();
});
await check("settings: the shortcut text tells in Margin from any app (D74)", async () => {
  await openSettings("Recording");
  const text = await settingsPage().getByText(/from any app/).innerText();
  assert(/Inside Margin/.test(text) && /⌘⇧R/.test(text), `shortcut help: ${text}`);
  await closeSettings();
});
await check("settings: with speaker separation off, a meeting has no speaker labels", async () => {
  await openSettings("Transcription");
  await toggle(/Tell speakers apart/).uncheck();
  await settled();
  assert(inSection("diarization", 'engine = "none"'), "diarization.engine not none");
  await closeSettings();
  dev("queue", audio, "QA no speakers");
  await page.locator(".row").filter({ hasText: "QA no speakers" }).first().waitFor({ timeout: 120000 });
  await page.locator(".row-job").waitFor({ state: "detached", timeout: 120000 });
  const md = fs.readFileSync(path.join(meetingsDir, meetingFiles().find((x) => x.includes("qa-no-speakers"))), "utf8");
  fs.writeFileSync(path.join(out, "no-speakers.md"), md);
  assert(md.includes("## Transcript"), "no transcript");
  assert(!/^\[(SPEAKER_\d+|Priya) \d+:\d\d\]/m.test(md), "transcript still has speaker labels");
  await openSettings("Transcription");
  await toggle(/Tell speakers apart/).check();
  await settled();
  assert(inSection("diarization", 'engine = "auto"'), "diarization not back on");
  await closeSettings();
});
missing = noLaunchSync;
await check("settings: keep audio for 7 days deletes only older audio", async () => {
  const recent = meetingFiles().find((x) => x.includes("qa-launch-sync"));
  const recentWav = path.join(meetingsDir, recent.replace(/\.md$/, ".wav"));
  const oldMd = path.join(meetingsDir, "2026-09-01-qa-old-meeting.md");
  const oldWav = oldMd.replace(/\.md$/, ".wav");
  const longAgo = new Date(Date.now() - 40 * 86400e3).toISOString();
  fs.writeFileSync(oldMd, fs.readFileSync(path.join(meetingsDir, recent), "utf8").replace(/^date: .*$/m, `date: ${longAgo}`).replace(/^title: .*$/m, "title: QA old meeting"));
  fs.copyFileSync(recentWav, oldWav);
  // The record of core names the audio that Margin made. The other old meeting has none (D108).
  fs.writeFileSync(path.join(marginHome, "state/jobs/archive/qa-old.json"), JSON.stringify({
    id: "qa-old", mode: "meeting", content_type: "meeting", title: "QA old meeting", audio_path: oldWav, output_path: oldMd,
    state: "complete", created_at: longAgo, recording_started_at: longAgo, recording_finished_at: longAgo, finished_at: longAgo,
  }));
  const noRecord = path.join(meetingsDir, "2026-09-02-qa-no-record.md");
  const noRecordWav = noRecord.replace(/\.md$/, ".wav");
  fs.copyFileSync(oldMd, noRecord);
  fs.copyFileSync(recentWav, noRecordWav);
  fs.utimesSync(noRecordWav, new Date(longAgo), new Date(longAgo));
  await openSettings("General");
  await page.getByLabel("Keep audio", { exact: true }).selectOption("7");
  await settled();
  assert(inSection("retention", "auto_cleanup = true") && inSection("retention", "successful_audio_days = 7"), "retention not written");
  assert(!fs.existsSync(oldWav), "old audio kept");
  assert(fs.existsSync(oldMd), "old meeting file removed");
  assert(fs.existsSync(recentWav), "recent audio removed");
  assert(fs.existsSync(noRecordWav), "audio that no record names removed");
  fs.rmSync(noRecord);
  fs.rmSync(noRecordWav);
  await page.getByLabel("Keep audio", { exact: true }).selectOption("0");
  await settled();
  assert(inSection("retention", "auto_cleanup = false"), "forever not restored");
  await closeSettings();
});

// ---------------------------------------------------------------- ask (stand-in claude)
const claudeDir = path.join(base, "fake-claude");
const claudeBin = path.join(claudeDir, windows ? "claude.exe" : "claude");
const claudeCalls = () => {
  const f = path.join(claudeDir, "calls.jsonl");
  return fs.existsSync(f) ? fs.readFileSync(f, "utf8").trim().split("\n").map((l) => JSON.parse(l)) : [];
};
const argAfter = (call, flag) => call.args[call.args.indexOf(flag) + 1];
const chatFile = (name) => path.join(marginHome, "state/chat", name);
const useFakeClaude = () => {
  const cfgPath = path.join(marginHome, "config.toml");
  const cfg = fs.readFileSync(cfgPath, "utf8").replace(/(\[summarization\][^[]*?)agent_command = (?:"[^"]*"|'[^']*')/s, (_, before) => `${before}agent_command = ${windows ? `'${claudeBin}'` : `"${claudeBin}"`}`);
  assert(cfg.includes(claudeBin), "could not point agent_command at the stand-in claude");
  fs.writeFileSync(cfgPath, cfg);
};
const answered = () => page.locator(".ask-a:not(.ask-pending)").last();

missing = noFollowUp;
await check("ask: not signed in says how to fix it", async () => {
  fs.rmSync(claudeDir, { recursive: true, force: true });
  fs.mkdirSync(claudeDir, { recursive: true });
  buildFakeClaude(claudeBin);
  fs.writeFileSync(path.join(claudeDir, "logged-out"), "");
  useFakeClaude();
  await page.locator(".row").filter({ hasText: "QA follow-up" }).first().click();
  await page.getByLabel("Meeting title").waitFor();
  await page.keyboard.press(`${ON.mod}+j`);
  await page.locator(".ask").waitFor({ timeout: 5000 });
  try {
    await page.locator(".ask-setup", { hasText: /isn't signed in.*run claude/ }).waitFor({ timeout: 8000 });
    assert(await page.locator(".ask-compose").getByRole("button", { name: "Ask" }).isDisabled(), "Ask enabled while not signed in");
    // D77: the input is locked, and the callout says that Ask never uses the summary engine.
    const input = page.getByLabel("Ask a question");
    assert(await input.isDisabled(), "the Ask input is enabled while Claude is not ready");
    assert((await input.getAttribute("placeholder")) === "Sign in to Claude to ask", `placeholder: ${await input.getAttribute("placeholder")}`);
    assert((await page.locator(".ask-setup").innerText()).includes("Ask always uses Claude Code."), "the callout does not say that Ask uses Claude Code");
    await page.screenshot({ path: path.join(out, "ask-not-signed-in.png") });
  } finally {
    fs.rmSync(path.join(claudeDir, "logged-out"), { force: true });
  }
  await button("Check again").click();
  await page.locator(".ask-setup").waitFor({ state: "detached", timeout: 8000 });
  const input = page.getByLabel("Ask a question");
  assert(!(await input.isDisabled()), "the Ask input stays locked when Claude is ready");
  assert((await input.getAttribute("placeholder")) !== "Sign in to Claude to ask", "the sign-in placeholder stays when Claude is ready");
});
await check("ask across all meetings streams an answer with meeting links", async () => {
  await page.locator(".ask").getByRole("radio", { name: "All meetings" }).click();
  await page.getByText("Across all your meetings").waitFor();
  await page.locator(".ask-chip", { hasText: "What did I commit to this week?" }).click();
  // The answer shows while it streams, before it is done.
  await page.waitForFunction(() => (document.querySelector(".ask-pending .md")?.textContent ?? "").includes("From"), null, { timeout: 10000 });
  await page.screenshot({ path: path.join(out, "ask-streaming.png") });
  await answered().locator(".ask-sources").waitFor({ timeout: 15000 });
  const text = await answered().innerText();
  assert(text.includes("build the settings screen"), `answer: ${text}`);
  assert(await answered().locator(".ask-sources .link-btn", { hasText: "QA launch sync" }).count(), "no QA launch sync source");
  const call = claudeCalls().at(-1);
  assert(fs.realpathSync(call.cwd) === fs.realpathSync(meetingsDir), `cwd ${call.cwd}`);
  assert(argAfter(call, "--tools") === "Read,Grep,Glob", `tools ${argAfter(call, "--tools")}`);
  assert(argAfter(call, "--permission-mode") === "dontAsk", "not dontAsk");
  assert(!call.args.includes("--resume") && !call.args.includes("--allowedTools"), "unexpected flags");
  assert(call.prompt.includes("QA launch sync") && call.prompt.includes("Question: What did I commit to this week?"), "prompt lacks the meeting list");
});
await check("ask: a follow-up continues the same conversation", async () => {
  await page.getByLabel("Ask a question").fill("And who owns it?");
  await page.keyboard.press("Enter");
  await page.locator(".ask-a:not(.ask-pending)", { hasText: "Following up on “What did I commit to this week?”" }).waitFor({ timeout: 15000 });
  const call = claudeCalls().at(-1);
  const saved = JSON.parse(fs.readFileSync(chatFile("all.json"), "utf8"));
  assert(argAfter(call, "--resume") === saved.session_id, `resume ${argAfter(call, "--resume")} vs ${saved.session_id}`);
  assert(call.prompt === "And who owns it?", `prompt: ${call.prompt.slice(0, 80)}`);
});
await check("ask: Stop ends a long answer and its process", async () => {
  await page.getByLabel("Ask a question").fill("slow: walk me through everything");
  await page.keyboard.press("Enter");
  await page.locator(".ask-pending .md", { hasText: "Still going through it" }).waitFor({ timeout: 10000 });
  const pid = Number(fs.readFileSync(path.join(claudeDir, "claude.pid"), "utf8"));
  await page.locator(".ask-compose").getByRole("button", { name: "Stop", exact: true }).click();
  await answered().locator(".quiet-note", { hasText: "Stopped." }).waitFor({ timeout: 5000 });
  await page.waitForTimeout(1200);
  let alive = true;
  try { process.kill(pid, 0); } catch { alive = false; }
  assert(!alive, `claude ${pid} still running`);
});
await check("ask: a meeting link in an answer opens that meeting", async () => {
  assert((await page.getByLabel("Meeting title").inputValue()) === "QA follow-up", "expected to start on QA follow-up");
  await page.locator(".ask-a .md-link-btn", { hasText: "QA launch sync" }).first().click();
  await page.waitForFunction(() => document.querySelector('[aria-label="Meeting title"]')?.value?.startsWith("QA launch sync"), null, { timeout: 5000 });
  assert(await page.locator(".ask").isVisible(), "Ask closed on navigation");
});
await check("ask about one meeting puts that meeting in context", async () => {
  await page.locator(".ask").getByRole("radio", { name: "This meeting" }).click();
  await page.getByText(/About “QA launch sync/).waitFor();
  await page.locator(".ask-chip", { hasText: "Draft a follow-up email" }).waitFor();
  await page.locator(".ask-chip", { hasText: "What decisions were made?" }).click();
  await answered().locator(".ask-sources").waitFor({ timeout: 15000 });
  const call = claudeCalls().at(-1);
  assert(/<meeting file="2026-[^"]*qa-launch-sync[^"]*\.md">/.test(call.prompt) && call.prompt.includes("## Transcript"), "meeting file not in the prompt");
  assert(!call.args.includes("--resume"), "a new meeting chat resumed a session");
});
await check("ask: history survives a reload", async () => {
  await page.reload();
  await page.locator(".row").filter({ hasText: "QA launch sync" }).first().click();
  // Closed, Ask is the bar at the bottom of the meeting; a click opens it.
  await page.locator(".ask-bar", { hasText: "Ask about this meeting" }).click();
  await page.locator(".ask-q", { hasText: "What decisions were made?" }).waitFor({ timeout: 8000 });
  await page.locator(".ask").getByRole("radio", { name: "All meetings" }).click();
  await page.locator(".ask-q", { hasText: "And who owns it?" }).waitFor();
  await page.locator(".ask .quiet-note", { hasText: "Stopped." }).waitFor();
});
await check("ask: Clear removes a conversation", async () => {
  await page.locator(".ask-head").getByRole("button", { name: "Clear" }).click();
  await page.locator(".ask-chip").first().waitFor();
  assert(!fs.existsSync(chatFile("all.json")), "all.json still there");
  assert(fs.readdirSync(path.join(marginHome, "state/chat")).length === 1, "the meeting chat should remain");
  await page.getByLabel("Ask a question").press("Escape");
  await page.locator(".ask").waitFor({ state: "detached" });
});

// ---------------------------------------------------------------- narrow window (D51)
await check("a narrow window shows one column and the sidebar as a drawer", async () => {
  await page.setViewportSize({ width: 520, height: 760 });
  try {
    await page.locator(".sidebar").first().waitFor({ state: "hidden" });
    await page.getByRole("button", { name: "Show sidebar" }).click();
    await page.locator(".row").filter({ hasText: "QA follow-up" }).first().click();
    await page.locator(".drawer-scrim").waitFor({ state: "detached" });
    await page.getByLabel("Meeting title").waitFor();
    assert((await page.locator(".transcript-col").count()) === 0, "a transcript column in a narrow window");
    await page.getByRole("radio", { name: "Transcript" }).click();
    await page.locator(".turn").first().waitFor();
    assert(!(await page.getByLabel("Meeting title").isVisible()), "the notes still show with Transcript picked");
    await page.screenshot({ path: path.join(out, "narrow-transcript.png") });
    await page.getByRole("radio", { name: "Notes" }).click();
    await page.getByLabel("Meeting title").waitFor();
  } finally {
    await page.setViewportSize({ width: 1180, height: 760 });
  }
  // ⌘\ (Ctrl+\ on Windows) hides and shows the docked sidebar.
  await page.keyboard.press(`${ON.mod}+\\`);
  await page.locator(".sidebar").first().waitFor({ state: "hidden" });
  await page.keyboard.press(`${ON.mod}+\\`);
  await page.locator(".sidebar").first().waitFor();
});
await check("settings in a narrow window: labelled navigation while it fits, named icons below that", async () => {
  await page.setViewportSize({ width: 700, height: 760 });
  try {
    await openSettings("General");
    assert(await settingsNav().getByText("Recording", { exact: true }).isVisible(), "no section labels at 700 px");
    await page.setViewportSize({ width: 520, height: 760 });
    assert(!(await settingsNav().getByText("Recording", { exact: true }).isVisible()), "labels crowd a 520 px window");
    const icon = settingsNav().getByRole("button", { name: "Recording", exact: true });
    assert((await icon.getAttribute("title")) === "Recording", "the icon has no tooltip");
    assert(await settingsPage().getByRole("heading", { level: 1, name: "General" }).isVisible(), "the section's name is not shown");
  } finally {
    await page.setViewportSize({ width: 1180, height: 760 });
  }
  await closeSettings();
});
await check("the calendar banner closes when the event is 5 minutes old", async () => {
  if (windows) return;
  const offer = { title: "QA standup", start: new Date().toISOString(), url: null, attendees: ["a@example.com"], open_minutes: 0.03 };
  await page.evaluate((o) => window.__E2E__.emit("calendar-upcoming", o), offer);
  const banner = page.locator(".call-banner", { hasText: "QA standup" });
  await banner.waitFor({ timeout: 3000 });
  await banner.waitFor({ state: "detached", timeout: 6000 });
});

missing = nothing;
await check("the notepad button narrows the window and brings it back (D57)", async () => {
  const toggle = page.getByRole("button", { name: "Notepad view" });
  assert((await toggle.getAttribute("aria-pressed")) === "false", "pressed in a wide window");
  await toggle.click();
  await page.locator(".shell.is-compact").waitFor({ timeout: 5000 });
  assert(page.viewportSize().width === 480, `width ${page.viewportSize().width}`);
  assert((await toggle.getAttribute("aria-pressed")) === "true", "not pressed in the notepad view");
  // The title row: the sidebar button, then the notepad button, on one line.
  const [a, b] = await Promise.all([page.locator(".sidebar-toggle").boundingBox(), toggle.boundingBox()]);
  assert(a.y === b.y && b.x > a.x + a.width - 1, `toggles: ${JSON.stringify([a, b])}`);
  await page.screenshot({ path: path.join(out, "notepad-view.png") });
  await toggle.click();
  await page.locator(".shell.is-compact").waitFor({ state: "detached", timeout: 5000 });
  assert(page.viewportSize().width === 1180, `width ${page.viewportSize().width}`);
});

// ---------------------------------------------------------------- settings: model switch
if (flag("--download")) {
  await check("switching to Fast downloads it with progress", async () => {
    await openSettings("Transcription");
    await page.getByRole("radio", { name: /Fast/ }).click();
    await page.getByText(/Downloading transcription model/).waitFor({ timeout: 15000 });
    await page.screenshot({ path: path.join(out, "download-progress.png") });
    await page.getByText("Models ready").waitFor({ timeout: 600000 });
    assert(fs.existsSync(path.join(marginHome, "state/models/ggml-base.bin")), "base model missing");
    await closeSettings();
  });
}

// ---------------------------------------------------------------- sounds and shortcut prefs
await check("settings: sounds and the global shortcut are saved", async () => {
  await openSettings("Recording");
  await page.getByLabel(/Play a sound/).uncheck();
  await page.getByLabel(/from any app/).check();
  await page.waitForTimeout(400);
  const prefs = JSON.parse(fs.readFileSync(path.join(marginHome, "prefs.json"), "utf8"));
  assert(prefs.mute_cues === true && prefs.record_shortcut === true, JSON.stringify(prefs));
  await closeSettings();
  await openSettings("Recording");
  assert(!(await page.getByLabel(/Play a sound/).isChecked()) && (await page.getByLabel(/from any app/).isChecked()), "prefs not shown after reopening");
  await page.getByLabel(/Play a sound/).check();
  await page.getByLabel(/from any app/).uncheck();
  await page.waitForTimeout(400);
  await closeSettings();
});
await macOnly("settings: automatic updates switch is saved", async () => {
  await openSettings("Updates");
  const sw = toggle(/Update automatically/);
  const was = await sw.isChecked();
  await sw.setChecked(!was);
  await page.waitForTimeout(400);
  const prefs = () => JSON.parse(fs.readFileSync(path.join(marginHome, "prefs.json"), "utf8"));
  assert(prefs().no_auto_update === was, `switch not saved: ${JSON.stringify(prefs())}`);
  await sw.setChecked(was);
  await page.waitForTimeout(400);
  await settingsPage().getByRole("button", { name: "Check now" }).waitFor();
  await closeSettings();
});
// ---------------------------------------------------------------- the recording chip (D53)
// The chip is its own page (chip.html) in its own window. Here it runs in a second page with
// the same bridge. The window itself (level, Spaces, size, place) needs the real app.
const openChip = async () => {
  const p = await ctx.newPage();
  p.on("pageerror", (e) => consoleErrors.push(`chip: ${e.message}`));
  p.on("console", (m) => m.type() === "error" && consoleErrors.push(`chip: ${m.text()}`));
  await p.addInitScript(`window.__E2E_BRIDGE__ = "http://127.0.0.1:${port.bridge}";`);
  await p.addInitScript({ path: path.join(root, "scripts/e2e/bridge-shim.js") });
  await p.setViewportSize({ width: 260, height: 52 });
  // The page asks for the state once at its start. An answer that comes after the events of a
  // check hides the chip again, because the backend records nothing.
  const asked = ["chip_hello", "recorder_view"].map((cmd) => p.waitForResponse((r) => r.request().postData()?.includes(`"cmd":"${cmd}"`)));
  await p.goto(`http://localhost:${port.ui}/chip.html`);
  // The window is transparent. A backdrop makes the screenshots readable.
  await p.addStyleTag({ content: `html { background: ${flag("--dark") ? "#05070a" : "#c7d9e8"} }` });
  await p.locator(".chip").waitFor({ state: "attached" });
  for (const answer of await Promise.all(asked)) await answer.finished();
  await p.waitForTimeout(100);
  return p;
};
const chipCalls = (p) => p.evaluate(() => window.__E2E__.calls);
const shootChip = (p, name) => p.screenshot({ path: path.join(out, `chip-${name}.png`) }).catch(() => {});
const latestSeq = async () => Number(await (await fetch(`http://127.0.0.1:${port.bridge}/latest`)).text());
const eventSince = async (name, since, timeout = 10000) => {
  const deadline = Date.now() + timeout;
  for (;;) {
    const found = (await bridgeEvents()).find((e) => e.seq > since && e.event === name);
    if (found) return found;
    assert(Date.now() < deadline, `no "${name}" event`);
    await page.waitForTimeout(200);
  }
};

await check("settings: the recording chip is on by default and is saved", async () => {
  await openSettings("Recording");
  const sw = toggle(/Show the recording chip/);
  assert(await sw.isChecked(), "the recording chip is not on by default");
  const prefs = () => JSON.parse(fs.readFileSync(path.join(marginHome, "prefs.json"), "utf8"));
  await sw.setChecked(false);
  await page.waitForTimeout(400);
  assert(prefs().no_recording_chip === true, `switch off not saved: ${JSON.stringify(prefs())}`);
  await sw.setChecked(true);
  await page.waitForTimeout(400);
  assert(prefs().no_recording_chip === false, `switch on not saved: ${JSON.stringify(prefs())}`);
  await closeSettings();
});
await check("chip: draws the time, the level and silence from the recorder events", async () => {
  const c = await openChip();
  assert(await c.locator(".chip.off").count(), "the chip shows with no recording");
  const emit = (event, payload) => c.evaluate(([e, p]) => window.__E2E__.emit(e, p), [event, payload]);
  await emit("recorder", { recording: true, stopping: false });
  await emit("chip-visible", true);
  await emit("recorder-tick", { elapsed_secs: 754, level: 30 });
  await c.locator(".chip:not(.off)").waitFor();
  assert((await c.locator(".time").innerText()) === "12:34", `time: ${await c.locator(".time").innerText()}`);
  await c.getByRole("button", { name: `${ON.app} is recording, 12 minutes. Open notes`, exact: true }).waitFor();
  const face = c.locator(".face");
  assert(Number(await c.locator(".chip").evaluate((el) => el.style.getPropertyValue("--lv"))) > 0.5, "no level halo");
  await c.waitForTimeout(500);
  await shootChip(c, "rest");
  // 21 s with no sound: the chip says so once, and the dot stays red.
  for (let t = 760; t <= 781; t += 3) await emit("recorder-tick", { elapsed_secs: t, level: 0 });
  await c.getByText("No sound comes in").waitFor();
  assert(await c.locator(".chip.silent .warn").isVisible(), "no mic mark");
  assert((await c.locator(".dot").evaluate((el) => getComputedStyle(el).backgroundColor)) !== "rgba(0, 0, 0, 0)", "the dot lost its red");
  await c.getByRole("status").getByText(/hears no sound/).waitFor();
  await c.waitForTimeout(300);
  await shootChip(c, "silent");
  await emit("recorder-tick", { elapsed_secs: 790, level: 0 });
  await c.locator(".chip.silent:not(.has-msg)").waitFor();
  await emit("recorder-tick", { elapsed_secs: 791, level: 12 });
  await c.locator(".chip:not(.silent)").waitFor();
  // VoiceOver hears the time once a minute, not each second.
  await c.getByRole("button", { name: `${ON.app} is recording, 13 minutes. Open notes`, exact: true }).waitFor();
  // Hover: Stop and Notes slide out. The window grows first.
  await face.hover();
  await c.locator(".chip.open").waitFor();
  await c.getByRole("button", { name: "Stop recording", exact: true }).waitFor();
  await c.getByRole("button", { name: "Open notes", exact: true }).waitFor();
  assert((await chipCalls(c)).includes("chip_width"), "the window was not resized for the controls");
  await c.waitForTimeout(300);
  await shootChip(c, "open");
  // Stop needs two clicks. The first arms it, and it disarms after 3 s.
  await c.getByRole("button", { name: "Stop recording", exact: true }).click();
  await c.getByRole("button", { name: "Click again to stop recording" }).waitFor();
  assert((await c.locator(".cbtn.stop").innerText()) === "Stop?", "the armed Stop does not say Stop?");
  await c.getByRole("status").getByText(/Click Stop again/).waitFor();
  await shootChip(c, "armed");
  await c.waitForTimeout(3300);
  await c.getByRole("button", { name: "Stop recording", exact: true }).waitFor({ timeout: 1000 });
  assert(!(await chipCalls(c)).includes("chip_stop"), "one click stopped the recording");
  // Leaving closes the controls.
  await c.mouse.move(2, 2);
  await c.locator(".chip:not(.open)").waitFor();
  // Keyboard: Tab opens the controls, arrows move the chip, Escape gives the focus back.
  // WebKit's Tab skips buttons unless macOS keyboard navigation is on. Option+Tab reaches every
  // control whatever the setting, so the check does not depend on this Mac's preferences.
  await c.keyboard.press("Alt+Tab");
  await c.locator(".chip.open").waitFor();
  await c.keyboard.press("ArrowDown");
  await c.keyboard.press("Shift+ArrowUp");
  await c.keyboard.press("Escape");
  await c.locator(".chip:not(.open)").waitFor();
  const keys = await chipCalls(c);
  assert(keys.filter((x) => x === "chip_nudge").length === 2 && keys.includes("chip_release_focus"), `calls: ${keys.join(", ")}`);
  // A drag moves the window and saves the place. It is not a click.
  const box = await face.boundingBox();
  await c.mouse.move(box.x + 20, box.y + 10);
  // The headless WebKit of Windows gives 0 for each place on the screen, and a drag is measured
  // there. This window does not move, so the place in the window stands in for it.
  if (windows) await c.evaluate(() => Object.defineProperty(MouseEvent.prototype, "screenY", { get() { return this.clientY; } }));
  await c.mouse.down();
  await c.mouse.move(box.x + 20, box.y + 30, { steps: 5 });
  // A slow computer draws the state later than the move.
  await c.locator(".chip.dragging").waitFor({ timeout: 3000 });
  await shootChip(c, "drag");
  await c.mouse.up();
  await c.waitForTimeout(200);
  const drag = await chipCalls(c);
  for (const cmd of ["chip_drag_start", "chip_drag", "chip_drag_end"]) assert(drag.includes(cmd), `${cmd} not called`);
  assert(!drag.includes("chip_open_notes"), "a drag opened the notes");
  // After Stop: red goes, and the chip says Saving until it slides out.
  await emit("recorder", { recording: true, stopping: true });
  await c.locator(".chip.saving").getByText("Saving", { exact: true }).waitFor();
  await c.getByRole("button", { name: "Saving the recording" }).waitFor();
  await c.waitForTimeout(300);
  await shootChip(c, "saving");
  await emit("chip-visible", false);
  await c.locator(".chip.off").waitFor();
  await c.close();
});
// The chip follows a real (simulated) recording.
if (simulate) {
await check("chip: Start hides the window, and the live view can shrink to the chip", async () => {
  const since = await latestSeq();
  await page.keyboard.press(`${ON.mod}+Shift+I`);
  await page.locator(".page-live").waitFor({ timeout: 10000 });
  await eventSince("shrink-to-chip", since);
  const again = await latestSeq();
  await page.getByRole("button", { name: "Shrink to the recording chip" }).click();
  await eventSince("shrink-to-chip", again);
});
let chip = null;
await check("chip: follows the recording, and Notes brings back the live notes", async () => {
  chip = await openChip();
  await chip.locator(".chip:not(.off)").waitFor({ timeout: 5000 });
  const t0 = await chip.locator(".time").innerText();
  await chip.waitForFunction((t) => document.querySelector(".time").textContent !== t, t0, { timeout: 5000 });
  await page.getByLabel("Meeting title").fill("QA chip");
  await page.getByLabel("Your notes").click();
  await page.keyboard.type("- typed before the chip");
  // Away from the live notes, as if the window had been used for something else.
  await page.locator(".row").filter({ hasText: "QA follow-up" }).first().click();
  await page.locator(".page-live").waitFor({ state: "detached" });
  const since = await latestSeq();
  await chip.locator(".face").hover();
  await chip.getByRole("button", { name: "Open notes", exact: true }).click();
  await eventSince("open-live", since);
  await page.locator(".page-live").waitFor({ timeout: 5000 });
  await page.waitForFunction(() => document.activeElement?.getAttribute("aria-label") === "Your notes", null, { timeout: 3000 });
  assert(await page.evaluate(() => document.activeElement.selectionStart === document.activeElement.value.length), "the caret is not at the end of the notes");
  await page.keyboard.type("\nthe last line"); // Return continues the list with "- "
  await page.waitForTimeout(800); // the live view saves the draft after 350 ms
});
await check("chip: Stop needs two clicks, says Saving, and keeps the notes", async () => {
  const stopBtn = () => chip.getByRole("button", { name: /stop recording/i });
  await audioRecorded();
  await chip.locator(".face").hover();
  await stopBtn().click();
  await chip.getByRole("button", { name: "Click again to stop recording" }).waitFor();
  const view = await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("recorder_view"));
  assert(view.recording && !view.stopping, "the first click stopped the recording");
  await stopBtn().click();
  await chip.locator(".chip.saving").waitFor({ timeout: 3000 });
  await page.getByText(/Transcribing|Queued|Telling speakers apart|Saving/).first().waitFor({ timeout: 15000 });
  const deadline = Date.now() + 180000;
  while (!fileTitled("QA chip") || (await page.locator(".row-job").count()) > 0) {
    assert(Date.now() < deadline, "the meeting stopped from the chip did not finish");
    await page.waitForTimeout(500);
  }
  const md = fs.readFileSync(path.join(meetingsDir, fileTitled("QA chip")), "utf8");
  assert(md.includes("- typed before the chip\n- the last line"), "notes typed before the chip Stop are missing");
  await chip.close();
});
}

if (simulate) {
  await check("a recording started from Settings takes over the window", async () => {
    await openSettings("Recording");
    await page.keyboard.press(`${ON.mod}+Shift+I`);
    await page.locator(".page-live").waitFor({ timeout: 10000 });
    await settingsPage().waitFor({ state: "detached" });
    await page.getByLabel("Meeting title").fill("QA from settings");
    await audioRecorded();
    await page.getByRole("button", { name: "Stop" }).click();
    await page.locator(".row").filter({ hasText: "QA from settings" }).first().waitFor({ timeout: 20000 });
    // Wait for the file and the end of the job. The job row can go before the file is
    // written, and a file written later changes the meeting count that reset checks.
    const deadline = Date.now() + 180000;
    while (!fileTitled("QA from settings") || (await page.locator(".row-job").count()) > 0) {
      assert(Date.now() < deadline, "the meeting recorded from Settings did not finish");
      await page.waitForTimeout(500);
    }
  });
}

// ---------------------------------------------------------------- Apple Speech live transcript (D56)
await macOnly("settings: the live transcript is Whisper by default, and Apple Speech is saved", async () => {
  await openSettings("Recording");
  const sel = page.locator("#live-transcript");
  assert((await sel.inputValue()) === "whisper", `default: ${await sel.inputValue()}`);
  await sel.selectOption("en-US");
  await page.waitForTimeout(400);
  const prefs = JSON.parse(fs.readFileSync(path.join(marginHome, "prefs.json"), "utf8"));
  assert(prefs.live_transcript === "en-US", `not saved: ${JSON.stringify(prefs)}`);
});
if (simulate) {
  await macOnly("Apple Speech writes the live transcript, with You and Them from the stems", async () => {
    const helper = path.join(root, "src-tauri/target/debug/margin-speech");
    const ready = (await import("node:child_process")).spawnSync(helper, ["check", "en-US"]).status === 0;
    if (!ready) {
      console.log("     skipped: Apple Speech is not ready on this Mac (macOS 26 and the en-US assets)");
      return;
    }
    await page.keyboard.press(`${ON.mod}+Shift+R`);
    await page.locator(".page-live").waitFor({ timeout: 10000 });
    await page.getByLabel("Meeting title").fill("QA apple speech");
    try {
      // The call has 25 s of speech. Each source gets its own lines.
      const until = Date.now() + 60000;
      let who = [];
      while (!(who.includes("You") && who.includes("Them")) && Date.now() < until) {
        await page.waitForTimeout(500);
        who = await page.locator(".live-speaker").allInnerTexts();
      }
      const lines = (await page.locator(".live-line").allInnerTexts()).join(" | ");
      assert(who.includes("You") && who.includes("Them"), `speakers seen: ${who.join(",")}; lines: ${lines}`);
      assert(/launch plan/i.test(lines), `Apple Speech lines: ${lines}`);
    } finally {
      await page.getByRole("button", { name: "Stop" }).click();
    }
    const deadline = Date.now() + 180000;
    while (!meetingFiles().some((f) => f.includes("qa-apple-speech")) || (await page.locator(".row-job").count()) > 0) {
      assert(Date.now() < deadline, "the Apple Speech meeting did not finish");
      await page.waitForTimeout(500);
    }
  });
}
await macOnly("settings: back to the Whisper live transcript", async () => {
  await openSettings("Recording");
  await page.locator("#live-transcript").selectOption("whisper");
  await page.waitForTimeout(400);
  const prefs = JSON.parse(fs.readFileSync(path.join(marginHome, "prefs.json"), "utf8"));
  assert(!prefs.live_transcript, `still set: ${JSON.stringify(prefs)}`);
  await closeSettings();
});

// ---------------------------------------------------------------- reset
await check("a long meeting's transcript and notes scroll", async () => {
  // A long meeting: hundreds of turns. The columns must scroll, not grow past the window.
  // Two hours: core writes [100:00] and later with no limit on the minutes, and each of
  // those lines must stay its own turn.
  const turns = Array.from({ length: 400 }, (_, i) => `[SPEAKER_${i % 3} ${Math.floor(i * 18 / 60)}:${String((i * 18) % 60).padStart(2, "0")}] Line ${i} of a long meeting about the bill of materials.`);
  const notes = Array.from({ length: 80 }, (_, i) => `- note ${i}`).join("\n");
  fs.writeFileSync(path.join(meetingsDir, "2026-11-05-qa-long-meeting.md"),
    `---\ntitle: QA long meeting\ntype: meeting\ndate: 2026-11-05T10:36:00+05:30\nduration: 2h 0m\n---\n\n## Notes\n\n${notes}\n\n## Transcript\n\n${turns.join("\n")}\n`);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.locator(".row").filter({ hasText: "QA long meeting" }).first().click();
  await page.locator(".turn").nth(399).waitFor({ state: "attached", timeout: 8000 });
  assert((await page.locator(".turn").count()) === 400, `${await page.locator(".turn").count()} turns, not 400`);
  assert((await page.locator(".turn").nth(399).locator(".ts").innerText()) === "119:42", "the last turn's time");
  for (const col of [".transcript-col", ".notes-col"]) {
    const [sh, ch, bottom, vh] = await page.locator(col).evaluate((el) => [el.scrollHeight, el.clientHeight, el.getBoundingClientRect().bottom, window.innerHeight]);
    assert(bottom <= vh + 0.5, `${col} ends at ${bottom}px, below the window (${vh}px)`);
    assert(sh > ch, `${col} does not overflow (${sh} vs ${ch})`);
    await page.locator(col).hover();
    await page.mouse.wheel(0, 2000);
    await page.waitForTimeout(300);
    assert((await page.locator(col).evaluate((el) => el.scrollTop)) > 0, `${col} did not scroll`);
  }
});

await check("reset keeps meetings and models, then runs setup again", async () => {
  // Reset removes the logs. Keep them with the report.
  fs.cpSync(path.join(marginHome, "state/logs"), path.join(out, "logs"), { recursive: true });
  const before = meetingFiles().length;
  await openSettings("Start over");
  await button(`Reset ${ON.app}…`).click();
  // Esc closes the dialog and keeps Settings open; focus goes back to the button.
  await page.keyboard.press("Escape");
  await page.getByRole("alertdialog").waitFor({ state: "detached" });
  assert(await settingsPage().isVisible(), "Esc in the Reset dialog left Settings");
  assert((await focusedText()) === `Reset ${ON.app}…`, `focus on ${await focusedText()}, not Reset ${ON.app}…`);
  await button(`Reset ${ON.app}…`).click();
  await page.getByText(`Reset ${ON.app}?`).waitFor();
  await page.getByText(/Keep my meetings \(\d+ in/).waitFor();
  await page.getByRole("alertdialog").getByRole("button", { name: `Reset ${ON.app}` }).click();
  await page.getByText("Notes in your words.").waitFor({ timeout: 10000 });
  assert(!fs.existsSync(path.join(marginHome, "config.toml")), "config not removed");
  assert(!fs.existsSync(path.join(marginHome, "prefs.json")), "prefs not removed");
  assert(fs.existsSync(path.join(marginHome, "state/models")), "models removed");
  assert(!loginItemThere(), "open at login not turned off");
  assert(meetingFiles().length === before, `meetings changed: ${before} -> ${meetingFiles().length}`);
});
await check("reset also clears Ask history", async () => {
  assert(!fs.existsSync(path.join(marginHome, "state/chat")), "state/chat survived reset");
});
missing = noLaunchSync;
await check("after re-onboarding the kept meetings are back", async () => {
  // Keyboard only: Return takes each step with its default.
  for (const heading of ["Where should meetings go?", `Let ${ON.app} hear the meeting.`, "Want summaries too?", "Add your calendar?", "You're ready."]) {
    await page.keyboard.press("Enter");
    await page.getByText(heading).waitFor({ timeout: 5000 });
  }
  await page.keyboard.press("Enter");
  await page.locator(".row").filter({ hasText: "QA launch sync" }).first().waitFor({ timeout: 10000 });
});
missing = nothing;
await check("deleting meetings requires typing delete", async () => {
  await openSettings("Start over");
  await button(`Reset ${ON.app}…`).click();
  await page.getByText("Keep my meetings").click();
  const go = page.getByRole("alertdialog").getByRole("button", { name: `Reset ${ON.app}` });
  assert(await go.isDisabled(), "reset enabled without typing delete");
  await page.getByPlaceholder("delete").fill("delete");
  assert(!(await go.isDisabled()), "reset still disabled after typing delete");
  await page.getByRole("alertdialog").getByRole("button", { name: "Cancel" }).click();
  await closeSettings();
});

await macOnly("the fake calendar helper was never called, because the calendar is off", async () => {
  const log = fs.existsSync(calendarLog) ? fs.readFileSync(calendarLog, "utf8").trim() : "";
  assert(log === "", `the helper ran ${log.split("\n").length} time(s): ${log.split("\n").slice(0, 3).join(" | ")}`);
});
await check("no UI errors or failed commands", async () => {
  const errs = await page.evaluate(() => window.__E2E__.errors);
  const real = errs.filter((e) => !e.startsWith("request_permission"));
  assert(real.length === 0 && consoleErrors.length === 0, [...real, ...consoleErrors].join(" | "));
});

// How often each command ran: a check on redundant refreshes (docs/perf.md).
const calls = await page.evaluate(() => window.__E2E__.calls).catch(() => []);
const tally = Object.fromEntries(Object.entries(calls.reduce((n, c) => ({ ...n, [c]: (n[c] || 0) + 1 }), {})).sort((a, b) => b[1] - a[1]));
console.log(`commands: ${calls.length} (${Object.entries(tally).slice(0, 6).map(([k, v]) => `${k} ${v}`).join(", ")})`);
fs.writeFileSync(path.join(out, "report.json"), JSON.stringify({ results, skipped, calls: tally }, null, 2));
await browser.close();
for (const p of procs) p.kill();
const failed = results.filter((r) => !r.ok);
const notRun = results.filter((r) => r.notRun).length;
console.log(`\n${results.length - failed.length}/${results.length} passed${notRun ? `, ${notRun} not run` : ""}${skipped.length ? `, ${skipped.length} skipped` : ""}. Screenshots in ${out}`);
process.exit(failed.length ? 1 : 0);
