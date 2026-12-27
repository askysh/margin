// Titles, Copy, text size, the player and "Add to names and words" in the real UI (D124 to
// D128): headless WebKit and the real backend (`margin --dev serve`) in a sandbox. It needs
// no audio files and no models.
//
//   bun run build && (cd src-tauri && cargo build)
//   node scripts/e2e/polish.mjs [--shots <dir>]
//
// The meetings are the demo library with made-up people. --shots writes screenshots in
// light and dark. E2E_BRIDGE_PORT, E2E_UI_PORT and CARGO_TARGET_DIR work as in run.mjs.
//
// The bridge has no window to zoom, so a text size is checked as a browser does it: a page
// with fewer and larger pixels.
import { webkit } from "playwright";
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { MEETINGS, demoFile } from "./demo-meetings.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const argv = process.argv.slice(2);
const shots = argv.includes("--shots") ? path.resolve(argv[argv.indexOf("--shots") + 1]) : null;
const exe = process.platform === "win32" ? ".exe" : "";
const port = { bridge: process.env.E2E_BRIDGE_PORT || "4675", ui: process.env.E2E_UI_PORT || "4304" };
const bridge = `http://127.0.0.1:${port.bridge}`;

const base = fs.mkdtempSync(path.join(os.tmpdir(), "margin-polish-"));
const home = path.join(base, "home");
const marginHome = path.join(base, "margin");
const meetings = path.join(home, "Documents", "Meetings");
fs.mkdirSync(meetings, { recursive: true });
fs.mkdirSync(marginHome, { recursive: true });
fs.writeFileSync(path.join(marginHome, "prefs.json"), JSON.stringify({ onboarding_complete: true, mute_cues: true }));

const env = { ...process.env, HOME: home, USERPROFILE: home, APPDATA: path.join(home, "AppData", "Roaming"), LOCALAPPDATA: path.join(home, "AppData", "Local"), MARGIN_HOME: marginHome };
for (const k of Object.keys(env)) if (/^(path$|CLAUDE|ANTHROPIC)/i.test(k)) delete env[k];
env.PATH = [path.join(base, "none"), "/usr/bin", "/bin"].join(path.delimiter);
const bin = path.join(process.env.CARGO_TARGET_DIR || path.join(root, "src-tauri/target"), "debug", `margin${exe}`);
const procs = [
  spawn(bin, ["--dev", "serve", port.bridge], { env, stdio: "ignore" }),
  spawn(process.execPath, [path.join(root, "node_modules/vite/bin/vite.js"), "preview", "--port", port.ui, "--strictPort"], { cwd: root, stdio: "ignore" }),
];

let passed = 0;
const failures = [];
function check(name, ok, detail = "") {
  if (ok) passed++;
  else failures.push(`${name}${detail ? `: ${detail}` : ""}`);
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${ok || !detail ? "" : `: ${detail}`}`);
}
async function backend(cmd, args = {}) {
  const r = await (await fetch(`${bridge}/invoke`, { method: "POST", body: JSON.stringify({ cmd, args }) })).json();
  if (!r.ok) throw new Error(`${cmd}: ${r.error}`);
  return r.value;
}
async function until(what, look) {
  for (let i = 0; i < 100; i++) {
    const v = await Promise.resolve().then(look).catch(() => null);
    if (v) return v;
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`timed out: ${what}`);
}

/** Forty seconds of silence, as the recording beside a meeting. */
function silence(secs) {
  const data = Buffer.alloc(secs * 16000 * 2);
  const head = Buffer.alloc(44);
  head.write("RIFF", 0);
  head.writeUInt32LE(36 + data.length, 4);
  head.write("WAVEfmt ", 8);
  head.writeUInt32LE(16, 16);
  head.writeUInt16LE(1, 20);
  head.writeUInt16LE(1, 22);
  head.writeUInt32LE(16000, 24);
  head.writeUInt32LE(32000, 28);
  head.writeUInt16LE(2, 32);
  head.writeUInt16LE(16, 34);
  head.write("data", 36);
  head.writeUInt32LE(data.length, 40);
  return Buffer.concat([head, data]);
}

// The first demo meeting has a recording. One more has a title as core cuts it.
const CUT = "We Should Move the Beta to Thursday Because the Import Fi...";
const WHOLE = "We Should Move the Beta to Thursday Because the Import…";
const hero = MEETINGS[0];
for (const m of MEETINGS) fs.writeFileSync(path.join(meetings, m.file), demoFile(m));
fs.writeFileSync(path.join(meetings, hero.file.replace(/\.md$/, ".wav")), silence(40));
const long = { ...MEETINGS[1], title: CUT, iso: hero.iso, summary: ["The beta moves."] };
const longFile = path.join(meetings, "2026-01-05-we-should-move-the-beta.md");
fs.writeFileSync(longFile, demoFile(long));

const browser = await webkit.launch();
try {
  await until("the bridge", () => backend("boot"));
  await until("the page server", async () => (await fetch(`http://localhost:${port.ui}`)).ok);
  const settings = (await backend("boot")).settings;
  await backend("save_settings", { settings: { ...settings, output_dir: meetings, summary_engine: "none", user_name: "Maya Chen" } });

  const page = await openPage("light");
  const row = (title) => page.locator("[data-meeting]").filter({ hasText: title });
  await row(hero.title).waitFor();

  // Titles.
  const titles = await page.locator("[data-meeting] .row-title").allInnerTexts();
  check("a cut title ends at a word", titles.includes(WHOLE), titles.join(" | "));
  check("its file keeps what core wrote", fs.readFileSync(longFile, "utf8").includes(CUT));
  await row("We Should Move").click();
  await until("the title field", async () => (await page.locator(".title-field textarea").inputValue()) === WHOLE);
  await both("title", async (p) => {
    await p.locator("[data-meeting]").filter({ hasText: "We Should Move" }).click();
    await p.locator(".title-field textarea").waitFor();
  });

  // Copy: formatted text and Markdown together.
  await row(hero.title).click();
  await page.locator(".turn").first().waitFor();
  const copyButton = page.locator(".actions").getByRole("button", { name: "Copy", exact: true });
  check("the Copy button says what it does", (await copyButton.getAttribute("title")) === "Copy as formatted text. An editor that takes only text gets Markdown.");
  await copyButton.click();
  await page.getByRole("menuitem", { name: /Whole meeting/ }).click();
  await page.locator(".toast", { hasText: "Meeting copied." }).waitFor();
  const copied = await page.evaluate(() => window.__copied);
  check("the plain text is Markdown", copied.text.startsWith(`# ${hero.title}\n`) && copied.text.includes("- [ ] @Daniel Okafor:"), copied.text.slice(0, 80));
  check("the formatted text has headings, lists and boxes", ["<h1>", "<h2>Summary</h2>", "<ul><li>", "☐ @Daniel Okafor"].every((s) => copied.html.includes(s)) && !copied.html.includes("- ["), copied.html.slice(0, 200));

  // A file that is only in the cloud downloads first. The page and the player say so, and a
  // recording that did not come can be asked for again (D138).
  let refuse = true;
  await page.route(`${bridge}/invoke`, async (route) => {
    const cmd = JSON.parse(route.request().postData() || "{}").cmd;
    if (cmd === "read_meeting") await new Promise((done) => setTimeout(done, 2500));
    if (cmd !== "meeting_audio") return route.continue();
    await new Promise((done) => setTimeout(done, 2500));
    if (!refuse) return route.continue();
    refuse = false;
    return route.fulfill({ json: { ok: false, error: "no recording yet" }, headers: { "access-control-allow-origin": "*" } });
  });
  await row("We Should Move").click();
  await page.getByText("Opening the meeting…").waitFor();
  await row(hero.title).click();
  await page.getByText("Getting the recording ready.").waitFor();
  check("a slow file says that it opens", (await page.locator(".turn").count()) > 0);
  await page.locator(".player-note").getByRole("button", { name: "Try again" }).click();
  await page.locator(".player audio").waitFor({ state: "attached" });
  check("a recording that did not come can be tried again", (await page.locator(".player-note").count()) === 0);
  await page.unroute(`${bridge}/invoke`);

  // The list of the meetings comes late: the start page does not say that there are none.
  await page.route(`${bridge}/invoke`, async (route) => {
    if (JSON.parse(route.request().postData() || "{}").cmd === "list_meetings") await new Promise((done) => setTimeout(done, 5000));
    return route.continue();
  });
  await page.reload();
  await page.getByText("Reading your meetings…").waitFor();
  check("a slow list is not a first start", !(await page.getByText("Your first meeting starts here.").isVisible()) && !(await page.getByText("No meetings recorded yet today.").isVisible()));
  await row(hero.title).waitFor();
  check("the start page has the meetings then", (await page.getByText("Reading your meetings…").count()) === 0);
  await page.unroute(`${bridge}/invoke`);
  await row(hero.title).click();
  await page.locator(".turn").first().waitFor();

  // The player.
  const audio = () => page.evaluate(() => { const a = document.querySelector(".player audio"); return { paused: a.paused, at: a.currentTime, rate: a.playbackRate, length: a.duration }; });
  await until("the recording", async () => (await audio()).length > 30);
  const blur = () => page.evaluate(() => document.activeElement?.blur());
  await blur();
  await page.keyboard.press("Space");
  await until("playing", async () => !(await audio()).paused);
  check("Space plays", true);
  await page.keyboard.press("Space");
  await until("paused", async () => (await audio()).paused);
  check("Space pauses", true);
  await page.evaluate(() => (document.querySelector(".player audio").currentTime = 20));
  // Headless WebKit drops a key that lands while a jump is under way, so wait for each jump.
  const at = (secs) => until(`at ${secs} s`, async () => Math.abs((await audio()).at - secs) < 0.5 && !(await page.evaluate(() => document.querySelector(".player audio").seeking)));
  await page.keyboard.press("ArrowLeft");
  await at(10);
  check("Left goes 10 seconds back", true);
  await page.keyboard.press("ArrowRight");
  await at(20);
  await page.keyboard.press("ArrowRight");
  await at(30);
  check("Right goes 10 seconds forward", true);
  await page.getByRole("button", { name: "Back 10 seconds" }).click();
  await at(20);
  check("the button goes back", true);
  // After a click, Space plays and does not press the button again.
  await page.keyboard.press("Space");
  await until("playing after a click", async () => !(await audio()).paused);
  check("Space plays after a click on a button", (await audio()).at >= 19.5);
  await page.keyboard.press("Space");
  // In the notes, Space is a space.
  const notes = page.locator(".your-notes textarea");
  const before = await notes.inputValue();
  await notes.focus();
  await notes.press(process.platform === "darwin" ? "Meta+ArrowDown" : "Control+End");
  await page.keyboard.press("Space");
  await page.keyboard.press("ArrowLeft");
  check("Space in the notes types a space", (await notes.inputValue()) === `${before} ` && (await audio()).paused);
  await notes.fill(before);
  await page.getByRole("button", { name: /Playback speed/ }).click();
  check("the speed steps up", (await audio()).rate === 1.25 && (await page.locator(".speed-btn").innerText()) === "1.25×");
  await page.reload();
  await row(hero.title).click();
  await page.locator(".speed-btn").waitFor();
  await until("the speed again", async () => (await audio()).rate === 1.25);
  check("Margin remembers the speed", (await page.locator(".speed-btn").innerText()) === "1.25×");
  await both("player", async (p) => {
    await p.locator("[data-meeting]").filter({ hasText: hero.title }).click();
    await p.locator(".player").waitFor();
    await p.locator(".turn").first().waitFor();
  });

  // Add to names and words.
  const select = (word) => page.evaluate((word) => {
    const el = [...document.querySelectorAll(".turn-text")].find((t) => t.textContent.includes(word));
    const range = document.createRange();
    range.setStart(el.firstChild, el.textContent.indexOf(word));
    range.setEnd(el.firstChild, el.textContent.indexOf(word) + word.length);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
  }, word);
  const meetingFile = path.join(meetings, hero.file);
  const fileBefore = fs.readFileSync(meetingFile, "utf8");
  await select("funnel");
  const add = page.getByRole("button", { name: "Add to names and words" });
  await add.waitFor();
  await add.click();
  const dialog = page.getByRole("dialog", { name: "Add to names and words" });
  const box = dialog.locator("textarea");
  await until("the word in the box", async () => (await box.inputValue()) === "funnel");
  const selected = await box.evaluate((t) => t.value.slice(t.selectionStart, t.selectionEnd));
  check("the box has the word, selected", selected === "funnel");
  check("the box says what happens", (await dialog.innerText()).includes("It does not change this meeting."));
  await page.keyboard.type("Funnelytics");
  await dialog.getByRole("button", { name: "Save" }).click();
  await page.locator(".toast", { hasText: "Saved. It counts from your next meeting." }).waitFor();
  check("the word is in the list", (await backend("vocabulary")).join() === "Funnelytics", (await backend("vocabulary")).join());
  check("the meeting does not change", fs.readFileSync(meetingFile, "utf8") === fileBefore);
  // The menu is the way with the keyboard.
  await page.evaluate(() => getSelection().removeAllRanges());
  await page.locator(".actions").getByRole("button", { name: "More" }).press("Enter");
  await page.getByRole("menuitem", { name: "Add to names and words…" }).press("Enter");
  await until("the list", async () => (await box.inputValue()).startsWith("Funnelytics"));
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "detached" });
  check("More opens the box, and Escape closes it", true);
  await both("add-word", async (p) => {
    await p.locator("[data-meeting]").filter({ hasText: hero.title }).click();
    await p.locator(".turn").first().waitFor();
    // The text shows a moment before the page listens for a selection. So select until it does.
    await until("the button at the selection", async () => {
      await p.evaluate(() => {
        const el = [...document.querySelectorAll(".turn-text")].find((t) => t.textContent.includes("funnel"));
        const range = document.createRange();
        range.setStart(el.firstChild, el.textContent.indexOf("funnel"));
        range.setEnd(el.firstChild, el.textContent.indexOf("funnel") + 6);
        getSelection().removeAllRanges();
        getSelection().addRange(range);
      });
      return p.getByRole("button", { name: "Add to names and words" }).waitFor({ timeout: 1000 }).then(() => true);
    });
  });
  await both("add-word-box", async (p) => {
    await p.locator("[data-meeting]").filter({ hasText: hero.title }).click();
    await p.locator(".turn").first().waitFor();
    await p.locator(".actions").getByRole("button", { name: "More" }).click();
    await p.getByRole("menuitem", { name: "Add to names and words…" }).click();
    await until("the list", async () => (await p.locator(".words-dialog textarea").inputValue()).startsWith("Funnelytics"));
  });

  // Text size: the setting and the keys.
  const size = async () => (await backend("boot")).prefs.text_size;
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.locator("#set-text-size").waitFor();
  await page.locator("#set-text-size").selectOption({ label: "125%" });
  await until("saved", async () => (await size()) === 125);
  check("Settings saves the size", true);
  // The bridge gives the page its events a moment later than the app does.
  const heard = () => new Promise((r) => setTimeout(r, 1500));
  await heard();
  await page.keyboard.press("Meta+=");
  await until("150", async () => (await size()) === 150 && (await page.locator("#set-text-size").inputValue()) === "150");
  check("plus makes it larger, and Settings follows", true);
  await heard();
  await page.keyboard.press("Meta+-");
  await until("125", async () => (await size()) === 125);
  await heard();
  await page.keyboard.press("Meta+0");
  await until("100", async () => (await size()) === 100 && (await page.locator("#set-text-size").inputValue()) === "100");
  check("minus and 0 work", true);

  // Two switches in quick succession. Both saves are slow, and between them the
  // page hears about the first one. That news does not know the second switch.
  await heard();
  let saves = 0;
  await page.route(`${bridge}/invoke`, async (route) => {
    const { cmd } = JSON.parse(route.request().postData() || "{}");
    if (cmd === "save_app_prefs") await new Promise((r) => setTimeout(r, ++saves === 1 ? 800 : 2000));
    return route.fallback();
  });
  await page.getByRole("navigation", { name: "Settings sections" }).getByRole("button", { name: "Recording", exact: true }).click();
  const pair = [page.getByLabel(/from any app/), page.getByLabel(/Play a sound/)];
  const were = await Promise.all(pair.map((s) => s.isChecked()));
  for (const s of pair) await s.click();
  let back = false;
  for (let i = 0; i < 40; i++) {
    back ||= (await pair[1].isChecked()) === were[1];
    await page.waitForTimeout(100);
  }
  const { record_shortcut, sound_cues } = (await backend("boot")).prefs;
  check("two quick switches both stay", saves === 2 && !back && record_shortcut !== were[0] && sound_cues !== were[1], JSON.stringify({ saves, back, were, record_shortcut, sound_cues }));
  await both("text-size-setting", async (p) => {
    await p.getByRole("button", { name: "Settings", exact: true }).click();
    await p.locator("#set-text-size").waitFor();
  });
  await page.context().close();

  // A narrow window at the smallest and the largest size: nothing is cut.
  const work = (await backend("create_folder", { name: "Work with a long name", color: "blue" }))?.id ?? (await backend("folders_state")).folders[0].id;
  const calendar = (id, name, on = true) => ({ id, name, on, folder: on ? `folder:${work}` : "invites" });
  // The answers of the pages that need a calendar. calendar.mjs has real ones.
  const calendars = {
    on: true, has_system: true, google: true, google_warns: true,
    sources: [
      { id: "s1", kind: "link", provider: "Google", label: "Team calendar of the whole company", on: true, updated: null, problem: "This link no longer works. Copy it again from your calendar.", ended: true, fix: "paste", calendars: [calendar("c", "Team calendar of the whole company")] },
      { id: "s2", kind: "google", provider: "Google", label: "maya.chen.with.a.long.name@example.com", on: true, updated: Math.round(Date.now() / 1000), problem: null, ended: false, fix: null, calendars: [calendar("a", "maya.chen.with.a.long.name@example.com"), calendar("b", "Sam Patel", false)] },
    ],
  };
  const standIns = {
    calendar_state: calendars,
    refresh_calendars: calendars,
    meeting_question: { meetings: ["Weekly review of the product with the whole team", "Hiring"].map((title, n) => ({ id: `e${n}`, title, start: "2026-01-05 10:00", folder: n ? null : { id: work, name: "Work with a long name" } })) },
  };
  for (const zoom of [0.9, 1.5]) {
    const name = `narrow-${Math.round(zoom * 100)}`;
    for (const scheme of ["light", "dark"]) {
      const narrow = await openPage(scheme, zoom, standIns);
      const look = async (view) => {
        await narrow.waitForTimeout(250);
        const bad = await cut(narrow);
        if (scheme === "light") check(`nothing is cut: ${view} at ${Math.round(zoom * 100)}%`, bad.length === 0, bad.join("; "));
        await shoot(narrow, `${name}-${view}-${scheme}`);
      };
      await narrow.locator(".page-home").waitFor();
      await look("home");
      await narrow.getByRole("button", { name: "Show sidebar" }).click();
      await narrow.locator("[data-meeting]").filter({ hasText: hero.title }).click();
      await narrow.locator(".player").waitFor();
      await narrow.getByRole("group", { name: "Which meeting is this?" }).waitFor();
      await look("meeting");
      await narrow.getByRole("radio", { name: "Transcript" }).click();
      await narrow.locator(".turn").first().waitFor();
      await look("transcript");
      await narrow.getByRole("button", { name: "Settings", exact: true }).click();
      await narrow.locator("#set-text-size").waitFor();
      await look("settings");
      for (const section of ["Recording", "Calendar", "Phone recordings"]) {
        await narrow.locator(".set-nav").getByRole("button", { name: section, exact: true }).click();
        await narrow.locator(".page-settings h1").filter({ hasText: section }).waitFor();
        await look(section.toLowerCase().replace(" ", "-"));
      }
      await narrow.keyboard.press("Escape");
      await narrow.getByRole("button", { name: "Show sidebar" }).click();
      const folder = narrow.locator(".folder-row").filter({ hasText: "Work with a long name" });
      await folder.hover();
      await folder.locator(".folder-edit").click();
      await narrow.locator(".folder-dialog").waitFor();
      await look("folder-dialog");
      await narrow.context().close();
    }
  }
} catch (e) {
  failures.push(e.stack || String(e));
  console.log(`FAIL ${e}`);
} finally {
  await browser.close();
  for (const p of procs) p.kill();
}
console.log(`\n${passed} passed, ${failures.length} failed. Sandbox: ${base}`);
process.exit(failures.length ? 1 : 0);

/** A window of the app. With `zoom`, the narrowest window of the app at that text size. */
async function openPage(scheme, zoom, standIns = {}) {
  const viewport = zoom ? { width: Math.round(440 / zoom), height: Math.round(700 / zoom) } : { width: 1180, height: 760 };
  const ctx = await browser.newContext({ viewport, deviceScaleFactor: 2 * (zoom ?? 1), colorScheme: scheme });
  const page = await ctx.newPage();
  await page.route(`${bridge}/invoke`, async (route) => {
    const { cmd } = JSON.parse(route.request().postData() || "{}");
    // No models are needed, and on Windows core keeps the voices in the real profile.
    if (cmd === "list_voices" || cmd === "models_status") return route.fulfill({ status: 200, headers: { "Access-Control-Allow-Origin": "*" }, contentType: "application/json", body: '{"ok":true,"value":[]}' });
    if (cmd in standIns) return route.fulfill({ status: 200, headers: { "Access-Control-Allow-Origin": "*" }, contentType: "application/json", body: JSON.stringify({ ok: true, value: standIns[cmd] }) });
    return route.continue();
  });
  await page.addInitScript(`window.__E2E_BRIDGE__ = "${bridge}";`);
  await page.addInitScript({ path: path.join(root, "scripts/e2e/bridge-shim.js") });
  // Keep what the page copies. The clipboard of the computer is not touched.
  await page.addInitScript(() => {
    const read = async (item, type) => (await item.getType(type)).text();
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        write: async ([item]) => void (window.__copied = { html: await read(item, "text/html"), text: await read(item, "text/plain") }),
        writeText: async (text) => void (window.__copied = { text, html: "" }),
      },
    });
  });
  page.on("pageerror", (e) => {
    failures.push(`page error: ${e.message}`);
    console.log(`FAIL page error: ${e.stack || e.message}`);
  });
  await page.goto(`http://localhost:${port.ui}`);
  await page.locator(".pane").waitFor();
  return page;
}

/** What goes past the sides of the window, or past the sides of its own box. */
function cut(page) {
  return page.evaluate(() => {
    const width = document.documentElement.clientWidth;
    const bad = [];
    const name = (el) => `${el.tagName.toLowerCase()}.${[...el.classList].join(".")} "${(el.textContent || "").trim().slice(0, 24)}"`;
    if (document.documentElement.scrollWidth > width + 1) bad.push("the page scrolls sideways");
    const shown = (el) => el.getClientRects().length > 0 && getComputedStyle(el).visibility !== "hidden";
    for (const el of document.querySelectorAll(".pane button, .pane select, .pane input, .pane textarea, .pane h1, .pane .meta-line, .pane .player, .pane .actions, .pane .set-row, .dialog, .dialog button, .dialog input, .dialog select, .dialog textarea")) {
      if (!shown(el) || el.closest(".sidebar")) continue;
      const r = el.getBoundingClientRect();
      if (r.width && (r.right > width + 1 || r.left < -1)) bad.push(`outside the window: ${name(el)}`);
    }
    for (const el of document.querySelectorAll(".pane .notes-col, .pane .transcript-col, .pane .page-home, .pane .page-settings, .pane .meeting-question, .pane button, .dialog, .dialog button")) {
      if (shown(el) && el.scrollWidth > el.clientWidth + 1 && getComputedStyle(el).textOverflow !== "ellipsis") bad.push(`cut inside: ${name(el)}`);
    }
    for (const row of [...document.querySelectorAll(".mq-row")].filter(shown)) {
      const button = row.querySelector("button").getBoundingClientRect();
      for (const el of row.querySelectorAll(".mq-title, .mq-where, .mq-text")) {
        const r = el.getBoundingClientRect();
        if (r.right > button.left || r.width < 20) bad.push(`no room beside the button: ${name(el)}`);
      }
    }
    return [...new Set(bad)].slice(0, 6);
  });
}

/** The same view in light and dark, as pictures. */
async function both(name, go) {
  if (!shots) return;
  for (const scheme of ["light", "dark"]) {
    const page = await openPage(scheme);
    await page.locator("[data-meeting]").first().waitFor();
    await go(page);
    await shoot(page, `${name}-${scheme}`);
    await page.context().close();
  }
}

async function shoot(page, name) {
  if (!shots) return;
  fs.mkdirSync(shots, { recursive: true });
  for (const b of await page.locator(".call-banner").getByRole("button", { name: /Dismiss|Later/ }).all()) await b.click();
  await page.waitForTimeout(250);
  await page.screenshot({ path: path.join(shots, `${name}.png`) });
}
