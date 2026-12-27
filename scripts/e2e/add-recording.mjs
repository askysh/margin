// Add a recording, Notes and Phone recordings (DECISIONS.md D108), as a user sees them: the
// built UI in headless WebKit against the real backend in a sandbox, as in run.mjs.
//
//   bun run build && (cd src-tauri && cargo build)
//   node scripts/e2e/add-recording.mjs --audio meeting.wav --seed-models <models> [--m4a x.m4a]
//   node scripts/e2e/add-recording.mjs --audio meeting.wav --no-processing
//
// --audio           speech, shorter than 3 minutes (make-fixtures.sh makes meeting.wav)
// --m4a             the same as an m4a, to check a real phone format to the end
// --seed-models     the models folder. Needed when the recording is processed.
// --no-processing   the jobs stay in the queue. On Windows core opens the real voices.db when
//                   it processes a meeting, so a PC with a real %USERPROFILE%\.minutes can run
//                   only this part. Settings then gets an empty list of voices from the script.
//
// E2E_DIR, E2E_OUT, E2E_BRIDGE_PORT, E2E_UI_PORT and CARGO_TARGET_DIR work as in run.mjs.
import { webkit } from "playwright";
import { spawn, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { MEETINGS, demoFile } from "./demo-meetings.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const windows = process.platform === "win32";
const argv = process.argv.slice(2);
const option = (name) => (argv.includes(name) ? path.resolve(argv[argv.indexOf(name) + 1]) : null);
const [audio, seed, m4a] = [option("--audio"), option("--seed-models"), option("--m4a")];
const processing = !argv.includes("--no-processing");
if (!audio || (processing && !seed)) throw new Error("Usage: add-recording.mjs --audio <wav> (--seed-models <dir> | --no-processing) [--m4a <file>]");

const realMinutes = path.join(os.homedir(), ".minutes");
if (windows && processing && fs.existsSync(realMinutes)) throw new Error(`${realMinutes} exists, and core would open the voices in it. Use --no-processing.`);

const base = process.env.E2E_DIR || path.join(os.tmpdir(), "margin-add");
const out = process.env.E2E_OUT || path.join(base, "out");
const appName = process.platform === "win32" ? "Margin Notes" : "Margin"; // the name in the messages of the backend
const [home, marginHome, phone, downloads] = ["home", "margin", "Google Drive/Margin", "downloads"].map((d) => path.join(base, d));
const meetings = path.join(home, "Documents", "Meetings");
fs.rmSync(base, { recursive: true, force: true });
for (const dir of [out, home, phone, downloads, meetings, path.join(marginHome, "state/models")]) fs.mkdirSync(dir, { recursive: true });
if (seed) fs.cpSync(seed, path.join(marginHome, "state/models"), { recursive: true, dereference: true });
const env = { ...process.env, HOME: home, MARGIN_HOME: marginHome };
if (windows) Object.assign(env, { USERPROFILE: home, APPDATA: path.join(home, "AppData/Roaming"), LOCALAPPDATA: path.join(home, "AppData/Local") });
if (windows && processing) {
  const target = path.join(base, "dot-minutes");
  fs.mkdirSync(target);
  fs.symlinkSync(target, realMinutes, "junction");
  process.on("exit", () => fs.lstatSync(realMinutes, { throwIfNoEntry: false })?.isSymbolicLink() && fs.rmdirSync(realMinutes));
  for (const signal of ["SIGINT", "SIGTERM", "SIGBREAK"]) process.on(signal, () => process.exit(130));
}
const bin = path.join(process.env.CARGO_TARGET_DIR || path.join(root, "src-tauri/target"), "debug", windows ? "margin.exe" : "margin");
const port = { bridge: process.env.E2E_BRIDGE_PORT || "4646", ui: process.env.E2E_UI_PORT || "4275" };

// Setup is done: the config from the binary, and the flag that setup writes.
execFileSync(bin, ["--dev", "list"], { env });
fs.writeFileSync(path.join(marginHome, "prefs.json"), JSON.stringify({ onboarding_complete: true, mute_cues: true }));
for (const m of MEETINGS) fs.writeFileSync(path.join(meetings, m.file), demoFile(m));
if (!processing) {
  // Core sees a worker that is alive (this script), so Margin starts no other. The models
  // only have to be there.
  fs.writeFileSync(path.join(marginHome, "state/processing-worker.pid"), String(process.pid));
  const config = fs.readFileSync(path.join(marginHome, "config.toml"), "utf8");
  const model = /\[transcription\][^[]*?\nmodel = "([^"]+)"/s.exec(config)?.[1] ?? "small";
  for (const name of [`ggml-${model}.bin`, "ggml-silero-v6.2.0.bin", "diarization/segmentation-community-1.onnx", "diarization/embedding-community-1.onnx"]) {
    const file = path.join(marginHome, "state/models", name);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    if (!fs.existsSync(file)) fs.writeFileSync(file, "not a model");
  }
}

// Without processing, a finished Note comes from this file, written as core writes it.
if (!processing) {
  fs.mkdirSync(path.join(meetings, "memos"));
  const note = `---\ntitle: Seeds and the fence\ntype: memo\ndate: ${new Date(Date.now() - 86_400_000).toISOString()}\nduration: 41s\nsource: voice-memos\naction_items:\n- assignee: Maya Chen\n  task: Ask Daniel about the fence\n  status: open\n---\n\n## Summary\n\n- Seeds first, then the fence.\n\n## Transcript\n\n[0:00] Before the weekend I want to buy seeds for the garden.\n[0:05] Tomatoes, beans, and something that flowers early.\n[0:11] Ask Daniel about the fence, he knew somebody who repairs it.\n[0:32] And the shed key is still with the neighbour.\n`;
  fs.writeFileSync(path.join(meetings, "memos", "seeds.md"), note);
  fs.copyFileSync(audio, path.join(meetings, "memos", "seeds.wav"));
}

const vite = path.join(root, "node_modules/vite/bin/vite.js");
const log = fs.openSync(path.join(out, "bridge.log"), "w");
let bridge = null;
const answers = async (url) => {
  for (let i = 0; i < 240; i++) {
    if (await fetch(url).then((r) => r.ok, () => false)) return;
    await new Promise((r) => setTimeout(r, 250));
  }
  throw new Error(`no answer from ${url}`);
};
const startBridge = async () => {
  bridge = spawn(bin, ["--dev", "serve", port.bridge], { env, stdio: ["ignore", log, log] });
  await answers(`http://127.0.0.1:${port.bridge}/latest`);
};
const ui = spawn(process.execPath, [vite, "preview", "--port", port.ui, "--strictPort"], { cwd: root, stdio: "ignore" });
process.on("exit", () => [bridge, ui].forEach((p) => p?.kill()));
await Promise.all([startBridge(), answers(`http://localhost:${port.ui}`)]);
const browser = await webkit.launch();

const pageErrors = [];
const lostRequests = [];
const openPage = async (options = {}) => {
  const context = await browser.newContext({ viewport: { width: 1180, height: 760 }, deviceScaleFactor: 2, ...options });
  const page = await context.newPage();
  page.on("pageerror", (e) => pageErrors.push(e.message));
  page.on("requestfailed", (r) => lostRequests.push(`${(r.postData() ?? r.url()).slice(0, 80)}: ${r.failure()?.errorText}`));
  await page.addInitScript(`window.__E2E_BRIDGE__ = "http://127.0.0.1:${port.bridge}";`);
  await page.addInitScript({ path: path.join(root, "scripts/e2e/bridge-shim.js") });
  if (!processing) {
    await page.addInitScript(() => {
      const real = window.__TAURI_INTERNALS__.invoke;
      window.__TAURI_INTERNALS__.invoke = (cmd, args) => (cmd === "list_voices" ? Promise.resolve([]) : real(cmd, args));
    });
  }
  await page.goto(`http://localhost:${port.ui}`);
  await page.locator(".page-home").waitFor({ timeout: 15000 });
  return page;
};
const agent = (os) => ({ userAgent: `Mozilla/5.0 (${os}) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15` });
const page = await openPage(agent("Windows NT 10.0; Win64; x64"));

const results = [];
const shot = (name, p = page) => p.screenshot({ path: path.join(out, `${name}.png`), animations: "disabled" });
async function check(name, fn) {
  try {
    await fn();
    results.push({ name, ok: true });
    console.log(`ok   ${name}`);
  } catch (e) {
    const error = String(e?.message ?? e).split("\n")[0];
    results.push({ name, ok: false, error });
    console.log(`FAIL ${name}: ${error}`);
    await shot(`FAIL-${results.length}`).catch(() => {});
    // What the calls of the page answered. A list that did not load looks like an empty one.
    const failed = await page.evaluate(() => ({ errors: window.__E2E__.errors, calls: window.__E2E__.calls })).catch(() => null);
    console.log(`     ${JSON.stringify({ ...failed, lostRequests })}`);
  }
}
const assert = (cond, msg) => {
  if (!cond) throw new Error(msg);
};
const button = (name) => page.getByRole("button", { name, exact: true });
const drop = (...files) => page.evaluate((paths) => window.__E2E__.emit("tauri://drag-drop", { paths, position: { x: 1, y: 1 } }), files);
const pick = (value) => page.evaluate((v) => void (window.__E2E__.pickFolder = v), value);
const jobs = () => page.evaluate(() => window.__TAURI_INTERNALS__.invoke("list_jobs"));
const inbox = () => page.evaluate(() => window.__TAURI_INTERNALS__.invoke("phone_inbox"));
const fingerprint = (file) => `${createHash("sha256").update(fs.readFileSync(file)).digest("hex")} ${fs.statSync(file).mtimeMs}`;
const until = async (what, test, ms = 60_000) => {
  for (const end = Date.now() + ms; Date.now() < end; await new Promise((r) => setTimeout(r, 400))) {
    if (await test()) return;
  }
  throw new Error(`waited too long: ${what}`);
};
/** A WAV with other content: `secs` of the speech, from the start. */
const cut = (name, secs, dir = downloads) => {
  const wav = fs.readFileSync(audio);
  const rate = wav.readUInt32LE(28);
  const data = wav.subarray(wav.indexOf("data") + 8).subarray(0, Math.floor(secs * rate / 4) * 4);
  const head = Buffer.alloc(44);
  head.write("RIFF", 0); head.writeUInt32LE(36 + data.length, 4); head.write("WAVEfmt ", 8); head.writeUInt32LE(16, 16);
  wav.copy(head, 20, 20, 36);
  head.write("data", 36); head.writeUInt32LE(data.length, 40);
  const file = path.join(dir, name);
  fs.writeFileSync(file, Buffer.concat([head, data]));
  return file;
};
const when = new Date(Date.now() - 9 * 86_400_000);
when.setHours(10, 31, 0, 0);

const garden = path.join(downloads, "Garden plan.wav");
fs.copyFileSync(audio, garden);
fs.utimesSync(garden, when, when);
const before = fingerprint(garden);

await check("home and the Record menu offer it", async () => {
  await button("Add a recording").waitFor();
  await shot("home");
  await button("More recording options").click();
  await page.getByRole("menuitem", { name: /Add a recording/ }).waitFor();
  await shot("record-menu");
  await page.keyboard.press("Escape");
});
await check("files over the window show where to drop", async () => {
  await page.evaluate(() => window.__E2E__.emit("tauri://drag-enter", { paths: ["x.m4a"], position: { x: 1, y: 1 } }));
  await page.getByText("Drop to add the recording").waitFor();
  await shot("drop");
  await page.evaluate(() => window.__E2E__.emit("tauri://drag-leave", {}));
  await page.getByText("Drop to add the recording").waitFor({ state: "detached" });
});
await check("a dropped file becomes a job, with its name as the title and its own date", async () => {
  await drop(garden);
  await page.getByRole("heading", { name: "Garden plan" }).waitFor();
  const [job] = await jobs();
  assert(job.added?.note === true && job.added.name === "Garden plan.wav", JSON.stringify(job.added));
  assert(Math.abs(new Date(job.recording_started_at) - when) < 2000, `date ${job.recording_started_at}`);
  assert((await page.getByText("Telling speakers apart").count()) === 0, "a Note has a speaker step");
  assert(fingerprint(garden) === before, "the source changed");
  await shot("processing");
});
if (processing) {
  await check("it becomes a Note: the words, no speakers, a quiet mark in the list", async () => {
    await until("the note", async () => (await jobs()).every((j) => j.state === "complete"), 240_000);
    await page.locator(".note-text p").first().waitFor();
    assert((await page.locator(".speakers, .turn, .transcript-col").count()) === 0, "speakers in a Note");
    assert(!/Speaker \d|SPEAKER_/.test(await page.locator(".page-meeting").innerText()), "a speaker label in a Note");
    await page.locator(".row.selected", { hasText: "Note" }).waitFor();
    const file = path.join(meetings, "memos", fs.readdirSync(path.join(meetings, "memos")).find((f) => f.endsWith(".md")));
    const text = fs.readFileSync(file, "utf8");
    assert(/^type: memo$/m.test(text) && /^title: Garden plan$/m.test(text), text.slice(0, 200));
    assert(text.includes(`date: ${when.getFullYear()}-`) && !text.includes(`date: ${new Date().toISOString().slice(0, 10)}`), "the date is today");
    assert(fingerprint(garden) === before, "the source changed");
    await shot("note");
  });
}
if (!processing) {
  await check("a Note shows its words and action items, with no speakers and a quiet mark", async () => {
    await page.locator(".row", { hasText: "Seeds and the fence" }).click();
    await page.locator(".note-text p").nth(1).waitFor();
    assert((await page.locator(".speakers, .turn, .transcript-col").count()) === 0, "speakers in a Note");
    assert((await page.locator(".note-text").innerText()).includes("for the garden. Tomatoes"), "the lines are not joined");
    await page.getByText("Ask Daniel about the fence", { exact: true }).waitFor();
    await page.locator(".row.selected", { hasText: "Note" }).waitFor();
    await shot("note");
    await button("More").click();
    await page.getByRole("menuitem", { name: "Turn into a meeting…" }).waitFor();
    await shot("note-more");
    await page.keyboard.press("Escape");
  });
}
await check("the same recording again says so and opens the first one", async () => {
  const again = path.join(downloads, "copy.wav");
  fs.copyFileSync(audio, again);
  await button("Settings").click();
  await drop(again);
  await page.getByText("You added this recording before").waitFor();
  await shot("duplicate");
  await button("Open it").click();
  await page.getByRole("region", { name: "Settings" }).waitFor({ state: "detached" });
  await (processing ? page.locator(".note-text") : page.getByRole("heading", { name: "Garden plan" })).waitFor();
  assert((await jobs()).length === 1, "a second job");
});
await check("files that Margin cannot take are named, each with its reason", async () => {
  const opus = path.join(downloads, "PTT-20261224-WA0001.opus");
  // A voice note: Margin reads Opus by itself, also with no ffmpeg.
  fs.copyFileSync(path.join(root, "src-tauri/testdata/tone16.opus"), opus);
  fs.writeFileSync(path.join(downloads, "empty.m4a"), "");
  await drop(opus, path.join(downloads, "empty.m4a"), cut("Budget review.wav", 12));
  await page.getByText("2 added, 1 not added").waitFor();
  assert((await page.locator(".add-report").innerText()).includes("“empty.m4a” is empty."), "no reason for the empty file");
  const lines = await page.locator(".add-report").innerText();
  assert(!lines.includes("WA0001"), "the voice note was not added");
  await shot("refused");
  await button("OK").click();
});
await check("a cut file is added, and says how much is missing", async () => {
  const half = cut("Half a talk.wav", 21);
  const bytes = fs.readFileSync(half);
  fs.writeFileSync(half, bytes.subarray(0, 44 + (bytes.length - 44) / 3));
  const print = fingerprint(half);
  await drop(half);
  await page.getByText("A part of the recording is missing").waitFor();
  const text = await page.locator(".add-report").innerText();
  assert(text.includes(`${appName} added the 7 s that it could read`) && text.includes("it has 21 s"), text);
  assert(fingerprint(half) === print, "the source changed");
  await shot("in-part");
  await button("OK").click();
});
await check("phone recordings: off at first, and a question about old files with their number", async () => {
  cut("Old idea.wav", 7, phone);
  cut("Older idea.wav", 8, phone);
  await button("Settings").click();
  await button("Phone recordings").click();
  const toggle = page.getByRole("switch", { name: /Add recordings from a folder/ });
  assert(!(await toggle.isChecked()), "on by default");
  await shot("phone-off");
  await pick(phone);
  await toggle.click();
  await page.getByText("There are 2 recordings in this folder already.", { exact: false }).waitFor();
  await shot("phone-question");
  assert(!(await inbox()).on, "on before the answer");
  await button("Only new ones").click();
  await until("the switch", async () => (await inbox()).on);
  await page.getByText(/pass through Google Drive/).waitFor();
});
const fresh = path.join(phone, "Recording 7.wav");
await check("a new file in the folder is added once, and stays there", async () => {
  cut("Recording 7.wav", 9, phone);
  const print = fingerprint(fresh);
  await until("the phone file", async () => (await jobs()).some((j) => j.added?.name === "Recording 7.wav"));
  assert(fingerprint(fresh) === print, "the source changed");
  assert(!(await jobs()).some((j) => /idea/.test(j.added?.name)), "an old file was added");
  await shot("phone-on");
});
await check("after a restart and a rename it is not added again", async () => {
  const count = (await jobs()).length;
  bridge.kill();
  await new Promise((r) => bridge.once("exit", r));
  fs.renameSync(fresh, path.join(phone, "Kitchen.wav"));
  await startBridge();
  await new Promise((r) => setTimeout(r, 25_000));
  assert((await inbox()).on, "the switch did not stay on");
  assert((await jobs()).length === count, "the file was added again");
});
await check("a phone file that Margin cannot take shows in Settings", async () => {
  fs.writeFileSync(path.join(phone, "voice.3gp"), "x");
  await until("the problem", async () => (await inbox()).problems.length === 1);
  await page.reload();
  await page.locator(".page-home").waitFor();
  await button("Settings").click();
  await button("Phone recordings").click();
  await page.getByText("voice.3gp").waitFor();
  await shot("phone-problem");
});
if (processing) {
  await check("a meeting is made from a Note, and the Note stays as it is", async () => {
    await until("the queue", async () => (await jobs()).every((j) => ["complete", "needs-review"].includes(j.state)), 240_000);
    await button("Back").click();
    await page.locator(".row", { hasText: "Garden plan" }).click();
    await page.locator(".note-text").waitFor();
    await page.getByPlaceholder(/Add notes/).fill("Ask Maya about the seeds");
    await page.getByText("Saved", { exact: true }).waitFor();
    const memos = path.join(meetings, "memos");
    const note = path.join(memos, fs.readdirSync(memos).find((f) => f.includes("garden-plan") && f.endsWith(".md")));
    fs.appendFileSync(note, "\n## My thoughts\n\nWritten by hand in Obsidian.\n");
    const same = () => [note, note.replace(/\.md$/, ".wav")].map((f) => createHash("sha256").update(fs.readFileSync(f)).digest("hex")).join();
    const before = same();
    const count = (await jobs()).length;
    // The sound of a meeting with this name whose note somebody deleted.
    const day = path.basename(note, ".md");
    const orphan = path.join(meetings, `${day}.wav`);
    fs.writeFileSync(orphan, "the only copy");
    await button("More").click();
    await page.getByRole("menuitem", { name: "Turn into a meeting…" }).click();
    await until("the meeting", async () => (await jobs()).every((j) => ["complete", "needs-review"].includes(j.state)) && (await page.locator(".transcript-col .turn-speaker").count()) > 0, 240_000);
    await page.getByText(/^Made from your note/).waitFor();
    await shot("made-from-note");
    const file = (await jobs()).find((j) => j.id.startsWith("from-")).output_path;
    assert(file !== note && fs.existsSync(file.replace(/\.md$/, ".wav")), file);
    assert(/^type: meeting$/m.test(fs.readFileSync(file, "utf8")) && /^title: Garden plan$/m.test(fs.readFileSync(file, "utf8")), "not a meeting with the title");
    assert(same() === before, "the Note changed");
    const kept = fs.readdirSync(meetings).filter((f) => fs.statSync(path.join(meetings, f)).isFile() && fs.readFileSync(path.join(meetings, f), "utf8") === "the only copy");
    assert(path.basename(file, ".md") === day && kept[0] === `${day} (kept 1).wav`, `${path.basename(file)}, ${kept}`);
    // The links, and a second click.
    await page.locator(".made-from").getByRole("button", { name: "Garden plan" }).click();
    // This page is the one of Windows on each system.
    await page.getByText("Margin Notes made a meeting from this note").waitFor();
    await shot("note-with-meeting");
    await button("More").click();
    await page.getByRole("menuitem", { name: "Turn into a meeting…" }).click();
    await page.getByText(/^Made from your note/).waitFor();
    assert((await jobs()).length === count + 1, "a second click made another job");
    await button("Move the note to the Trash").click();
    await page.getByText(/^Made from your note/).waitFor({ state: "detached" });
    // The Trash of a sandbox is a folder in it.
    assert(!fs.existsSync(note) && fs.existsSync(file) && fs.existsSync(file.replace(/\.md$/, ".wav")), "the wrong file went");
    assert(fs.existsSync(path.join(marginHome, "trash", path.basename(note))), "the Note is not in the Trash");
  });
  if (m4a) {
    await check("an m4a from a phone goes to the end", async () => {
      await drop(m4a);
      const done = async () => (await jobs()).find((j) => j.added?.name === path.basename(m4a));
      await until("the m4a", async () => ["complete", "failed", "needs-review"].includes((await done())?.state), 240_000);
      assert((await done()).state === "complete", `state ${(await done()).state}: ${(await done()).error}`);
      assert(fs.existsSync((await done()).output_path.replace(/\.md$/, ".wav")), "the audio is not beside the meeting");
    });
  }
}
await check("the macOS text, dark", async () => {
  const mac = await openPage({ ...agent("Macintosh; Intel Mac OS X 10_15_7"), colorScheme: "dark" });
  await shot("home-mac-dark", mac);
  await mac.context().close();
});
await check("no page errors", async () => assert(pageErrors.length === 0, pageErrors.join(" | ")));

fs.writeFileSync(path.join(out, "report.json"), JSON.stringify(results, null, 2));
await browser.close();
const failed = results.filter((r) => !r.ok).length;
console.log(`${results.length - failed} of ${results.length} checks passed. ${out}`);
process.exit(failed ? 1 : 0);
