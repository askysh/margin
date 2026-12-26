// The start page, search and the Trash in the real UI (D120 to D123): headless WebKit and
// the real backend (`margin --dev serve`) in a sandbox. It needs no audio and no models.
//
//   bun run build && (cd src-tauri && cargo build)
//   node scripts/e2e/home.mjs [--shots <dir>]
//
// The meetings are the demo library with made-up people. --shots writes screenshots in
// light and dark. E2E_BRIDGE_PORT, E2E_UI_PORT and CARGO_TARGET_DIR work as in run.mjs.
//
// Some answers are stand-ins, because the sandbox cannot make them: the calendar (calendar.mjs
// has real ones), a job that is still being processed, the speech models (none are needed, and
// none show as missing), and the saved voices (on Windows, core keeps them in the real
// profile folder whatever the environment says).
//
// A debug build with MARGIN_HOME puts what goes to the Trash in $MARGIN_HOME/trash (trashcan.rs).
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
const port = { bridge: process.env.E2E_BRIDGE_PORT || "4665", ui: process.env.E2E_UI_PORT || "4294" };
const bridge = `http://127.0.0.1:${port.bridge}`;

const base = fs.mkdtempSync(path.join(os.tmpdir(), "margin-home-"));
const home = path.join(base, "home");
const marginHome = path.join(base, "margin");
const state = path.join(marginHome, "state");
const meetings = path.join(home, "Documents", "Meetings");
fs.mkdirSync(meetings, { recursive: true });
fs.mkdirSync(marginHome, { recursive: true });
fs.writeFileSync(path.join(marginHome, "prefs.json"), JSON.stringify({ onboarding_complete: true, mute_cues: true }));

const env = { ...process.env, HOME: home, USERPROFILE: home, APPDATA: path.join(home, "AppData", "Roaming"), LOCALAPPDATA: path.join(home, "AppData", "Local"), MARGIN_HOME: marginHome };
// Nothing on the PATH, so no `claude` of this computer can ever start.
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

const write = (file, text) => {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, text);
};
/** `days` before today at a clock time, as a meeting file has it. */
function dated(days, clock) {
  const d = new Date();
  d.setDate(d.getDate() - days);
  const [h, m] = clock.split(":").map(Number);
  d.setHours(h, m, 0, 0);
  const off = -d.getTimezoneOffset();
  const two = (n) => String(Math.floor(Math.abs(n))).padStart(2, "0");
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}T${two(d.getHours())}:${two(d.getMinutes())}:00${off < 0 ? "-" : "+"}${two(off / 60)}:${two(off % 60)}`;
}
const meeting = (title, days, clock, extra = {}) => {
  const iso = dated(days, clock);
  const file = `${iso.slice(0, 10)}-${title.toLowerCase().replace(/[^a-z0-9]+/g, "-")}.md`;
  return { title, iso, file, duration: "24m", people: ["Maya Chen", "Daniel Okafor"], summary: ["A short talk."], ...extra };
};

// Today, at clock times that are before now when the day is young too.
const now = new Date();
const clock = (hoursAgo) => {
  const d = new Date(Math.max(now.getTime() - hoursAgo * 3_600_000, new Date(now).setHours(0, 1, 0, 0)));
  return `${d.getHours()}:${String(d.getMinutes()).padStart(2, "0")}`;
};
const today = [meeting("Weekly product sync", 0, clock(1), MEETINGS[0] && { duration: MEETINGS[0].duration, summary: MEETINGS[0].summary, actions: MEETINGS[0].actions, notes: MEETINGS[0].notes, transcript: MEETINGS[0].transcript }), meeting("Support triage", 0, clock(3), { duration: "18m" }), meeting("Roadmap check", 0, clock(5), { duration: "41m" })];
const older = MEETINGS.slice(1);
const all = [...today, ...older];

const browser = await webkit.launch();
try {
  await until("the bridge", () => backend("boot"));
  await until("the page server", async () => (await fetch(`http://localhost:${port.ui}`)).ok);
  const settings = (await backend("boot")).settings;
  await backend("save_settings", { settings: { ...settings, output_dir: meetings, summary_engine: "none", user_name: "Maya Chen" } });

  // No meeting yet: the explanation stays.
  for (const scheme of ["light", "dark"]) {
    const page = await openPage(scheme);
    await page.getByText("Your first meeting starts here.").waitFor();
    check(`first run explains Margin (${scheme})`, (await page.locator(".home-choices .choice").count()) === 2);
    await shoot(page, `home-first-run-${scheme}`);
    await page.context().close();
  }

  for (const m of all) write(path.join(meetings, m.file), demoFile(m));
  for (const [name, color] of [["Work", "blue"], ["Personal", "clay"]]) await backend("create_folder", { name, color });
  const folders = (await backend("folders_state")).folders;
  const listed = async () => await backend("list_meetings");
  const pathOf = async (title) => (await listed()).find((m) => m.title === title).path;
  const moveTo = async (title, to) => backend("move_meetings", { paths: [await pathOf(title)], to });
  await moveTo("Weekly product sync", folders[0].id);
  await moveTo("Support triage", folders[1].id);
  await moveTo("Pricing workshop", folders[0].id);

  // A normal day.
  const events = [
    { title: "Design review", start: `${dated(0, "23:00").slice(0, 10)} 23:00`, id: "t1", end: Date.now() / 1000 + 3600 },
    { title: "Planning for the new year", start: `${dated(0, "23:30").slice(0, 10)} 23:30`, id: "t2", end: Date.now() / 1000 + 7200 },
  ];
  const working = async () => ({
    id: "job-demo", title: "Roadmap check", state: "diarizing", stage: "Separating speakers", output_path: await pathOf("Roadmap check"),
    created_at: new Date().toISOString(), error: null, draft: null, dismissed: false, recording_started_at: null, recording_finished_at: null, ready_at: null,
  });
  const job = await working();
  const standIns = { events, jobs: [job] };
  for (const scheme of ["light", "dark"]) {
    const page = await openPage(scheme, standIns);
    await page.locator(".home-event").first().waitFor();
    const rows = page.getByRole("region", { name: "Today", exact: true }).locator(".home-open");
    await until("the rows of today", async () => (await rows.count()) === 3);
    const titles = await rows.locator(".home-name").allInnerTexts();
    check(`Home lists today, newest first (${scheme})`, titles.join("|") === "Weekly product sync|Support triage|Roadmap check", titles.join("|"));
    check(`Home shows the state (${scheme})`, (await rows.nth(2).innerText()).includes("Being processed") && (await rows.nth(0).innerText()).includes("Ready"));
    check(`only the next event has Record call (${scheme})`, (await page.locator(".home-event").count()) === 2 && (await page.locator(".home-event button").count()) === 1);
    check(`the three ways to start are there (${scheme})`, (await page.locator(".home-record button").count()) === 3);
    await shoot(page, `home-day-${scheme}`);
    if (scheme === "light") {
      await rows.nth(0).click();
      await page.locator(".turn").first().waitFor();
      check("a click on a row opens the meeting", (await page.locator("textarea.title-field, .page-meeting textarea").first().inputValue()).length > 0);
    }
    await page.context().close();
  }
  // A hidden meeting never shows.
  await moveTo("Support triage", "hidden");
  {
    const page = await openPage("light", standIns);
    await page.locator(".home-open").first().waitFor();
    check("a hidden meeting is not on Home", !(await page.locator(".page-home").innerText()).includes("Support triage"));
    await page.context().close();
  }

  await placePages(folders, standIns);
  await switchOff(folders[0], standIns);
  await liveNotes();

  // A day with no meeting.
  const aside = path.join(base, "aside");
  fs.mkdirSync(aside);
  const files = () => fs.readdirSync(meetings, { recursive: true }).map(String).filter((f) => f.endsWith(".md"));
  const todays = files().filter((f) => today.some((m) => f.endsWith(m.file)));
  for (const f of todays) fs.renameSync(path.join(meetings, f), path.join(aside, path.basename(f)));
  for (const scheme of ["light", "dark"]) {
    const page = await openPage(scheme);
    await page.getByText("No meetings recorded yet today.").waitFor();
    check(`an empty day shows the last meetings (${scheme})`, (await page.getByRole("region", { name: "Your last meetings" }).locator(".home-open").count()) === 4);
    await shoot(page, `home-empty-${scheme}`);
    await page.context().close();
  }
  for (const f of todays) fs.renameSync(path.join(aside, path.basename(f)), path.join(meetings, f));

  // Dates in the search box.
  const pricing = older.find((m) => m.title === "Pricing workshop");
  const [y, mo, d] = pricing.iso.slice(0, 10).split("-").map(Number);
  const month = new Intl.DateTimeFormat("en-US", { month: "short" }).format(new Date(y, mo - 1, d));
  const rowsOf = (page) => page.locator("[data-meeting] .row-title").allInnerTexts();
  const search = (page, text) => page.getByLabel("Search meetings").fill(text);
  for (const scheme of ["light", "dark"]) {
    const page = await openPage(scheme);
    await page.locator("[data-meeting]").first().waitFor();
    await search(page, `plans ${d} ${month.toLowerCase()}`);
    await page.locator(".search-note").waitFor();
    await until("one hit", async () => (await page.locator("[data-meeting]").count()) === 1);
    check(`a date with a word finds that meeting (${scheme})`, (await rowsOf(page)).join() === "Pricing workshop");
    check(`the line says the date (${scheme})`, (await page.locator(".search-note").first().innerText()).startsWith("Showing meetings on "));
    await shoot(page, `search-date-${scheme}`);
    await page.context().close();
  }

  const page = await openPage("light");
  await page.locator("[data-meeting]").first().waitFor();
  await search(page, "yesterday");
  await until("yesterday", async () => (await rowsOf(page)).length === 2);
  check("yesterday finds the meetings of yesterday", (await rowsOf(page)).join("|") === "Design review: onboarding|Customer call with Northwind", (await rowsOf(page)).join("|"));

  // A result opens at its line. The notes keep every character. A click waits for the excerpt,
  // because until then the row shows the line of the search before.
  const open = async (text, excerpt) => {
    await search(page, text);
    const row = page.locator("[data-meeting]").filter({ hasText: "Weekly product sync" });
    await row.locator(".row-hit").filter({ hasText: excerpt }).waitFor();
    await row.click();
  };
  await open("closes on", "It closes on Monday");
  await page.locator(".turn.found").waitFor();
  check("a transcript hit is marked", (await page.locator(".turn.found").innerText()).includes("It closes on Monday"));
  await open("wait for the survey pricing:", "pricing: wait for the survey");
  await page.locator(".found-band").waitFor();
  const notes = page.locator(".your-notes textarea");
  const before = await notes.inputValue();
  check("a notes hit has a band behind its line", before.includes("- pricing: wait for the survey"));
  await shoot(page, "search-jump-notes-light");
  await notes.press(process.platform === "darwin" ? "Meta+ArrowDown" : "Control+End");
  await notes.type("\nnot saved yet");
  await page.locator("[data-meeting]").filter({ hasText: "Weekly product sync" }).click();
  await page.locator(".found-band").waitFor();
  // Enter on a list line starts the next item (NotesEditor), so the typed line gets a dash.
  const typed = await notes.inputValue();
  check("a second jump keeps what was typed", typed === `${before}\n- not saved yet`, JSON.stringify(typed));
  await until("the save", () => fs.readFileSync(path.join(meetings, files().find((f) => f.endsWith(today[0].file))), "utf8").includes("not saved yet"));
  await open("beta moves to", "The beta moves to");
  await page.locator(".summary-block .found").waitFor();
  check("a summary hit is marked", (await page.locator(".summary-block .found").innerText()).includes("moves to Thursday"));
  check("only the new mark shows", (await page.locator(".found, .found-band").count()) === 1);

  // In a folder, the search stays in it.
  await search(page, "");
  await page.locator(".folder-row").filter({ hasText: "Personal" }).locator(".folder-open").click();
  await search(page, "survey");
  await page.getByRole("button", { name: "Search everywhere" }).waitFor();
  await until("no hit", async () => (await page.locator("[data-meeting]").count()) === 0);
  check("a search stays in the chosen folder", true);
  await page.getByRole("button", { name: "Search everywhere" }).click();
  await until("hits", async () => (await page.locator("[data-meeting]").count()) > 0);
  check("one click searches everywhere", (await rowsOf(page)).includes("Weekly product sync"));
  await shoot(page, "search-folder-light");
  check("everywhere leaves Hidden out", !(await rowsOf(page)).includes("Support triage"));
  await search(page, "");
  await page.locator(".folder-row").filter({ hasText: "Hidden" }).locator(".folder-open").click();
  await search(page, "short talk");
  await until("the hidden hit", async () => (await rowsOf(page)).join() === "Support triage");
  check("Hidden is searched when Hidden is chosen", true);
  await page.context().close();

  {
    // The Trash leaves no name in Margin's folder.
    const gone = meeting("Zebra launch review", 2, "10:00", { people: ["Maya Chen", "Quokka Vendor"], summary: ["The pangolin clause."] });
    const file = path.join(meetings, gone.file);
    write(file, demoFile(gone));
    const full = await pathOf("Zebra launch review");
    const record = {
      id: "job-seeded", mode: "meeting", content_type: "meeting", title: gone.title, state: "complete", audio_path: full.replace(/\.md$/, ".wav"), output_path: full,
      created_at: gone.iso, recording_started_at: gone.iso, recording_finished_at: gone.iso, finished_at: gone.iso, user_notes: "the pangolin clause",
      calendar_event: { title: "Wombat Invite", start: "2026-01-01 10:00", minutes_until: 0, attendees: ["quokka@example.com"] },
    };
    write(path.join(state, "jobs", "archive", "job-seeded.json"), JSON.stringify(record));
    write(path.join(state, "events.jsonl"), `${JSON.stringify({ v: 1, seq: 1, event_type: "audio.processed", path: full, title: gone.title })}\n`);
    fs.mkdirSync(path.join(state, "logs"), { recursive: true });
    fs.appendFileSync(path.join(state, "logs", "margin.log"), `matched calendar event event=Wombat Invite attendees=1\npath=${full}\n`);
    write(path.join(state, "chat", "all.json"), JSON.stringify({ key: "all", meeting: null, messages: [{ role: "assistant", text: "The pangolin clause, from the Zebra launch review.", sources: [{ path: full, title: gone.title }], at: gone.iso }] }));
    const secrets = ["zebra", "Zebra", "Quokka Vendor", "quokka@example.com", "Wombat Invite", "pangolin"];
    // Each file below Margin's folder that holds one of the secrets, with the secrets in it.
    const named = () => fs.readdirSync(marginHome, { recursive: true }).map(String).flatMap((f) => {
      const p = path.join(marginHome, f);
      // The stand-in Trash holds the meeting itself.
      if (f.split(/[\\/]/)[0] === "trash" || !fs.statSync(p).isFile()) return [];
      const text = fs.readFileSync(p);
      const found = secrets.filter((s) => text.includes(s));
      return found.length ? [`${f} [${found}]`] : [];
    });
    check("before the Trash the folder names the meeting", named().length >= 4, named().join(", "));
    await backend("trash_meeting", { path: full });
    const trashed = path.join(marginHome, "trash", gone.file);
    check("the meeting is in the stand-in Trash", fs.existsSync(trashed) && !fs.existsSync(file));
    check("after the Trash no file in Margin's folder names it", named().length === 0, named().join(", "));
    const kept = JSON.parse(fs.readFileSync(path.join(state, "jobs", "archive", "job-seeded.json"), "utf8"));
    check("the job record stays, with its times", kept.finished_at === gone.iso && kept.output_path.startsWith("forgotten:"));
    // Put back from the Trash.
    fs.renameSync(trashed, file);
    const back = await backend("read_meeting", { path: full });
    check("a meeting that is put back opens", back.title === gone.title && back.times?.ready_at != null, JSON.stringify(back.times));
    await backend("meeting_facts", { path: full });
    check("its facts ask gives no error", true);
    await backend("list_jobs");
    await new Promise((r) => setTimeout(r, 1500));
    check("the jobs after that are fine", (await backend("list_jobs")).every((j) => j.title !== gone.title));
  }

  {
    // What needs the person (D134). The meetings folder is in a place of its own, as on a disk.
    const disk = path.join(base, "disk", "Team meetings");
    fs.cpSync(meetings, disk, { recursive: true });
    const now = (await backend("boot")).settings;
    await backend("save_settings", { settings: { ...now, output_dir: disk } });
    const wav = path.join(state, "current.wav");
    fs.writeFileSync(wav, Buffer.alloc(8000, 1));
    fs.renameSync(disk, `${disk} moved`);
    const top = { accounts: [{ id: folders[0].id, name: "Work" }, { id: folders[1].id, name: "Personal" }] };
    for (const scheme of ["light", "dark"]) {
      const page = await openPage(scheme, { notes: top });
      await page.getByText("Your meetings folder is not there.").waitFor();
      check(`a missing folder is no first run (${scheme})`, (await page.getByText("Your first meeting starts here.").count()) === 0);
      check(`kept audio shows its place (${scheme})`, (await page.locator(".callout").filter({ hasText: "a recording with no meeting" }).innerText()).includes("current.wav"));
      check(`Margin made no new folder (${scheme})`, !fs.existsSync(disk));
      await shoot(page, `home-needs-you-${scheme}`);
      if (scheme === "dark") {
        // The person chooses the place where the folder is now.
        await page.evaluate((to) => { window.__E2E__.pickFolder = to; }, `${disk} moved`);
        await page.getByRole("button", { name: "Choose the folder…" }).click();
        await page.getByText("Your meetings folder is not there.").waitFor({ state: "detached" });
        await until("the meetings of the chosen folder", async () => (await page.locator("[data-meeting]").count()) > 0);
        check("the chosen folder is saved", (await backend("boot")).settings.output_dir === `${disk} moved`);
        await page.locator(".home-accounts button").first().click();
        await page.getByRole("dialog").waitFor();
        check("a button opens the folder to choose its account", (await page.getByRole("dialog").locator("input").first().inputValue()) === "Work");
      }
      await page.context().close();
    }
    fs.rmSync(wav);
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

/** The home page of each place, the logo and the shortcut (D140). Work has a meeting of today,
 * Personal has none at all, and "Support triage" is hidden. */
async function placePages([work], standIns) {
  const events = [{ ...standIns.events[0], folder: work.id }, { ...standIns.events[1], folder: null }];
  const given = { ...standIns, events };
  for (const scheme of ["light", "dark"]) {
    const page = await openPage(scheme, given);
    await openPlace(page, "Work");
    await until("the page of Work", async () => (await shownOn(page)) === "Work: Weekly product sync, Design review");
    check(`a folder opens its own page (${scheme})`, true);
    await shoot(page, `home-folder-${scheme}`);
    await openPlace(page, "Personal");
    await page.getByText("No meetings in this folder yet.").waitFor();
    check(`an empty folder has one calm line (${scheme})`, (await shownOn(page)) === "Personal: " && (await page.locator(".home-calm").count()) === 1 && (await page.locator(".home-section").count()) === 0);
    await shoot(page, `home-folder-empty-${scheme}`);
    await page.context().close();

    const narrow = await openPage(scheme, { ...given, width: 440 });
    const drawer = () => narrow.locator(".drawer-open").count();
    await narrow.getByRole("button", { name: "Show sidebar" }).click();
    await shoot(narrow, `home-drawer-${scheme}`);
    await openPlace(narrow, "Work");
    await until("the page of Work", async () => (await shownOn(narrow)).startsWith("Work: "));
    check(`a folder in the drawer opens its page and closes the drawer (${scheme})`, (await drawer()) === 0);
    await shoot(narrow, `home-folder-narrow-${scheme}`);
    await narrow.getByRole("button", { name: "Show sidebar" }).click();
    await narrow.getByRole("button", { name: "Home", exact: true }).click();
    await until("All meetings", async () => (await selectedPlace(narrow)) === "All meetings");
    check(`the logo works in the drawer (${scheme})`, (await drawer()) === 0 && (await shownOn(narrow)).includes("Roadmap check"));
    await narrow.getByRole("button", { name: "Show sidebar" }).click();
    await narrow.getByLabel("Search meetings").fill("survey");
    await openPlace(narrow, "Work");
    check(`a search keeps its text and its results in the drawer (${scheme})`, (await drawer()) === 1 && (await narrow.getByLabel("Search meetings").inputValue()) === "survey");
    await narrow.context().close();
  }

  const page = await openPage("light", given);
  const row = (title) => page.locator("[data-meeting]").filter({ hasText: title });
  const isHome = async () => (await page.locator(".page-home").count()) === 1 && (await page.locator(".page-meeting").count()) === 0 && (await selectedPlace(page)) === "All meetings";
  await openPlace(page, "Hidden");
  await until("the page of Hidden", async () => (await shownOn(page)) === "Hidden: Support triage");
  check("Hidden has a page with its meetings", true);
  await openPlace(page, "Not sorted");
  await until("the page of Not sorted", async () => (await shownOn(page)) === "Not sorted: Roadmap check, Planning for the new year");
  check("Not sorted has the events with no folder", true);

  // Notes that are typed just before the click are saved.
  await openPlace(page, "Work");
  await row("Pricing workshop").click();
  const notes = page.locator(".your-notes textarea");
  await notes.click();
  await notes.press(process.platform === "darwin" ? "Meta+ArrowDown" : "Control+End");
  await notes.type("\nleft for the folder");
  await openPlace(page, "Work");
  check("a click on the same folder leaves the meeting", (await page.locator(".page-meeting").count()) === 0 && (await shownOn(page)).startsWith("Work: "));
  const saved = (await backend("list_meetings")).find((m) => m.title === "Pricing workshop").path;
  await until("the save", () => fs.readFileSync(saved, "utf8").includes("left for the folder"));
  check("the typed notes are in the file", true);

  await row("Pricing workshop").click();
  await page.locator(".page-meeting").waitFor();
  const logo = page.getByRole("button", { name: "Home", exact: true });
  check("the logo names its shortcut", (await logo.getAttribute("title")) === "Home (⌘⇧H)");
  await logo.click();
  await until("home", isHome);
  check("the logo opens the home page of All meetings", true);
  await page.keyboard.press("Tab");
  await page.keyboard.press("Shift+Tab");
  check("the logo has a focus ring", (await logo.evaluate((el) => el === document.activeElement && getComputedStyle(el).outlineStyle)) === "solid");
  await openPlace(page, "Work");
  await row("Pricing workshop").click();
  await page.locator(".page-meeting").waitFor();
  await page.keyboard.press("Meta+\\");
  await page.locator(".sidebar-hidden").waitFor();
  await page.keyboard.press("Meta+Shift+H");
  await until("home", isHome);
  check("the shortcut works with the sidebar closed", true);
  await page.keyboard.press("Meta+\\");
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.locator(".page-settings").waitFor();
  await page.keyboard.press("Meta+Shift+H");
  await until("home", async () => (await page.locator(".page-settings").count()) === 0 && (await isHome()));
  check("the shortcut works from Settings", true);

  // A drop on a folder is no click on it.
  const [from, to] = [await row("Design review: onboarding").boundingBox(), await page.locator(".folder-row").filter({ hasText: "Personal" }).boundingBox()];
  await page.mouse.move(from.x + 40, from.y + 12);
  await page.mouse.down();
  await page.mouse.move(to.x + 50, to.y + to.height / 2, { steps: 8 });
  await page.mouse.up();
  await until("the move", async () => (await backend("list_meetings")).find((m) => m.title === "Design review: onboarding").folder !== "");
  check("a drop on a folder does not open it", await isHome());
  await backend("move_meetings", { paths: [(await backend("list_meetings")).find((m) => m.title === "Design review: onboarding").path], to: "" });
  await page.context().close();

  const windows = await openPage("light", { ...given, agent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36 Edg/140.0" });
  await openPlace(windows, "Work");
  await windows.keyboard.press("Control+Shift+H");
  await until("home", async () => (await selectedPlace(windows)) === "All meetings");
  check("Ctrl+Shift+H works on Windows", (await windows.getByRole("button", { name: "Home", exact: true }).getAttribute("title")) === "Home (Ctrl+Shift+H)");
  await windows.context().close();
}

/** "Show on the home page" is off for a folder: only the page of All meetings changes. */
async function switchOff(folder, standIns) {
  const goes = { ...standIns.jobs[0], id: "job-goes", title: "Budget call", output_path: null, folder: folder.id };
  const given = { events: [{ ...standIns.events[0], folder: folder.id }, standIns.events[1]], jobs: [goes] };
  const files = async () => JSON.stringify((await backend("folders_state")).folders.map(({ on_home, ...rest }) => rest));
  const before = await files();
  for (const scheme of ["light", "dark"]) {
    const page = await openPage(scheme, given);
    await until("the page with Work", async () => ["Weekly product sync", "Budget call", "Design review"].every((t) => shownOn(page).then((s) => s.includes(t))));
    const row = page.locator(".folder-row").filter({ hasText: folder.name });
    await row.hover();
    await row.locator(".folder-edit").click();
    const toggle = page.getByRole("switch", { name: "Show on the home page" });
    await toggle.waitFor();
    check(`the settings button does not open the folder (${scheme})`, (await selectedPlace(page)) === "All meetings");
    check(`the switch is on by default (${scheme})`, await toggle.isChecked());
    await toggle.click();
    await until("the accounts", () => page.locator("#folder-account").isEnabled());
    await shoot(page, `home-folder-dialog-${scheme}`);
    await page.getByRole("button", { name: "Save", exact: true }).click();
    await page.getByRole("dialog").waitFor({ state: "detached" });
    const all = await until("the page without Work", async () => {
      const text = await shownOn(page);
      return !text.includes("Weekly product sync") && text;
    });
    check(`off: no meeting, recording or event of the folder on All meetings (${scheme})`, !/Budget call|Design review/.test(all) && all.includes("Planning for the new year"), all);
    check(`off: the list still has the meeting (${scheme})`, (await page.locator("[data-meeting]").filter({ hasText: "Weekly product sync" }).count()) === 1);
    await page.getByLabel("Search meetings").fill("survey");
    await until("the search", async () => (await page.locator("[data-meeting] .row-hit").count()) > 0);
    check(`off: the search finds it (${scheme})`, (await page.locator("[data-meeting]").allInnerTexts()).some((t) => t.includes("Weekly product sync")));
    await page.getByLabel("Search meetings").fill("");
    await openPlace(page, folder.name);
    await until("the page of Work", async () => (await shownOn(page)).startsWith(`${folder.name}: `));
    const own = await shownOn(page);
    check(`off: the page of the folder has all of it (${scheme})`, ["Weekly product sync", "Budget call", "Design review"].every((t) => own.includes(t)), own);
    check(`off: nothing else of the folder changed (${scheme})`, (await files()) === before && (await backend("folders_state")).folders.find((f) => f.id === folder.id).on_home === false);
    await backend("set_folder_on_home", { id: folder.id, on: true });
    await page.context().close();
  }
}

/** During a recording, a folder leaves the live notes, and the notes stay. The recording is a
 * stand-in: the page gets the event that a real one sends. */
async function liveNotes() {
  const page = await openPage("light", { draft: true });
  await page.locator(".home-open").first().waitFor();
  const recorder = { ...(await backend("boot")).recorder, recording: true, kind: "call", started_at: new Date().toISOString() };
  await page.evaluate((r) => window.__E2E__.emit("recorder", r), recorder);
  const notes = page.locator(".page-live textarea.notes");
  await notes.fill("- typed in the call");
  await openPlace(page, "Work");
  await until("the page of Work", async () => (await shownOn(page)).startsWith("Work: "));
  check("a second recording cannot start from the page", await page.locator(".home-record .btn-primary").isDisabled());
  await page.locator(".row-live").click();
  check("the live notes stay when you leave them", (await notes.inputValue()) === "- typed in the call");
  await page.keyboard.press("Meta+Shift+H");
  await page.locator(".page-home").waitFor();
  await page.locator(".row-live").click();
  check("the shortcut keeps them too", (await notes.inputValue()) === "- typed in the call");
  await page.context().close();
}

function openPlace(page, name) {
  return page.locator(".folder-row").filter({ hasText: name }).locator(".folder-open").click();
}
async function selectedPlace(page) {
  return (await page.locator(".folder-row.selected .folder-name").textContent()).trim();
}
/** The heading of the home page, then its meetings and its events, as one line of text. */
async function shownOn(page) {
  const names = await page.locator(".home-open .home-name").allInnerTexts();
  const events = await page.locator(".home-event .home-name").allInnerTexts();
  return `${await page.locator(".home-title").innerText()}: ${[...names, ...events].join(", ")}`;
}

/** A window of the app, with the stand-ins of this run. */
async function openPage(scheme, standIns = {}) {
  const viewport = standIns.width ? { width: standIns.width, height: 700 } : { width: 1180, height: 760 };
  const ctx = await browser.newContext({ viewport, deviceScaleFactor: 2, colorScheme: scheme, userAgent: standIns.agent });
  const page = await ctx.newPage();
  const answer = (route, value) => route.fulfill({ status: 200, headers: { "Access-Control-Allow-Origin": "*" }, contentType: "application/json", body: JSON.stringify({ ok: true, value }) });
  await page.route(`${bridge}/invoke`, async (route) => {
    const { cmd } = JSON.parse(route.request().postData() || "{}");
    if (cmd === "list_voices" || cmd === "models_status") return answer(route, []);
    if (cmd === "today_events" && standIns.events) return answer(route, standIns.events);
    if (cmd === "list_jobs" && standIns.jobs) return answer(route, standIns.jobs);
    if (standIns.draft && (cmd === "set_draft_notes" || cmd === "set_recording_title")) return answer(route, null);
    if (cmd === "home_notes" && standIns.notes) return answer(route, { ...(await backend(cmd)), ...standIns.notes });
    return route.continue();
  });
  await page.addInitScript(`window.__E2E_BRIDGE__ = "${bridge}";`);
  await page.addInitScript({ path: path.join(root, "scripts/e2e/bridge-shim.js") });
  page.on("pageerror", (e) => failures.push(`page error: ${e.message}`));
  await page.goto(`http://localhost:${port.ui}`);
  await page.locator(".sidebar").waitFor({ state: standIns.width ? "attached" : "visible" });
  return page;
}

async function shoot(page, name) {
  if (!shots) return;
  fs.mkdirSync(shots, { recursive: true });
  for (const b of await page.locator(".call-banner").getByRole("button", { name: /Dismiss|Later/ }).all()) await b.click();
  await page.mouse.move(1179, 759);
  await page.waitForTimeout(300);
  await page.screenshot({ path: path.join(shots, `${name}.png`) });
}
