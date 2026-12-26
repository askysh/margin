// The folders and the Claude accounts in the real UI (D107): headless WebKit, the real
// backend (`margin --dev serve`) in a sandbox, and the stand-in `claude` of the Rust tests
// (src-tauri/tests/fake/claude.rs). It needs no audio, no models and no sign-in.
//
//   bun run build && (cd src-tauri && cargo build)
//   node scripts/e2e/folders.mjs [--shots <dir>]
//
// The meetings are the demo library with made-up people. --shots writes screenshots in
// light and dark. E2E_BRIDGE_PORT, E2E_UI_PORT and CARGO_TARGET_DIR work as in run.mjs.
//
// The page never asks the backend for the saved voices: on Windows, core keeps them in the
// real profile folder whatever the environment says. `list_voices` answers an empty list here.
import { webkit } from "playwright";
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { MEETINGS, demoFile } from "./demo-meetings.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const argv = process.argv.slice(2);
const shots = argv.includes("--shots") ? path.resolve(argv[argv.indexOf("--shots") + 1]) : null;
const exe = process.platform === "win32" ? ".exe" : "";
const port = { bridge: process.env.E2E_BRIDGE_PORT || "4655", ui: process.env.E2E_UI_PORT || "4284" };
const bridge = `http://127.0.0.1:${port.bridge}`;

const base = fs.mkdtempSync(path.join(os.tmpdir(), "margin-folders-"));
const home = path.join(base, "home");
const meetings = path.join(home, "Documents", "Meetings");
const claudeDir = path.join(home, ".local", "bin");
fs.mkdirSync(claudeDir, { recursive: true });
fs.mkdirSync(meetings, { recursive: true });
fs.mkdirSync(path.join(base, "margin"), { recursive: true });
fs.writeFileSync(path.join(base, "margin", "prefs.json"), JSON.stringify({ onboarding_complete: true, mute_cues: true }));
execFileSync("rustc", ["--edition", "2021", "-o", path.join(claudeDir, `claude${exe}`), path.join(root, "src-tauri/tests/fake/claude.rs")]);
for (const [dir, email, org] of [[".claude", "maya@example.org", ""], [".claude-work", "maya@example.com", "Example"]]) {
  fs.mkdirSync(path.join(home, dir), { recursive: true });
  fs.writeFileSync(path.join(home, dir, ".claude.json"), "{}");
  fs.writeFileSync(path.join(home, dir, "who"), `${email}\n${org}\n`);
}
// Two of the meetings have an address in their invite, for the rules.
for (const m of MEETINGS) {
  const invited = /Customer call|Pricing/.test(m.title) ? { ...m, people: [...m.people, "sam@example.com"] } : m;
  fs.writeFileSync(path.join(meetings, m.file), demoFile(invited));
}

const env = { ...process.env, HOME: home, USERPROFILE: home, APPDATA: path.join(home, "AppData", "Roaming"), LOCALAPPDATA: path.join(home, "AppData", "Local"), MARGIN_HOME: path.join(base, "margin") };
// Only the stand-in is on the PATH, so the real `claude` can never start.
for (const k of Object.keys(env)) if (/^path$/i.test(k)) delete env[k];
env.PATH = [claudeDir, "/usr/bin", "/bin"].join(path.delimiter);
for (const k of Object.keys(env)) if (/^(CLAUDE|ANTHROPIC)/i.test(k)) delete env[k];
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
const files = () => fs.readdirSync(meetings, { recursive: true }).map((f) => String(f).replaceAll("\\", "/")).filter((f) => f.endsWith(".md")).sort();
const file = (title) => MEETINGS.find((m) => m.title === title).file;
const calls = () => (fs.existsSync(path.join(claudeDir, "calls")) ? fs.readdirSync(path.join(claudeDir, "calls")) : []).map((d) => ({
  account: fs.readFileSync(path.join(claudeDir, "calls", d, "account"), "utf8"),
  cwd: fs.readFileSync(path.join(claudeDir, "calls", d, "cwd"), "utf8"),
}));

const browser = await webkit.launch();
try {
  await until("the bridge", () => backend("boot"));
  await until("the page server", async () => (await fetch(`http://localhost:${port.ui}`)).ok);
  const settings = (await backend("boot")).settings;
  const { claude_path: found } = await backend("summary_backends");
  if (!found?.startsWith(home)) throw new Error(`Margin found another claude than the stand-in: ${found}`);
  await backend("save_settings", { settings: { ...settings, output_dir: meetings, summary_engine: "claude", user_name: "Maya Chen" } });

  const page = await openPage("light");
  const row = (title) => page.locator("[data-meeting]").filter({ hasText: title });
  const place = (name) => page.locator(".folder-row").filter({ hasText: name });
  const count = async (name) => (await place(name).locator(".folder-count").innerText()).trim();
  const toast = () => page.locator(".toast").last();
  const menuItem = (name) => page.locator(".move-menu").getByText(name, { exact: true });
  const moved = (f) => until(`${f} on disk`, () => files().includes(f));

  // No folders yet: one quiet line, and nothing else is new.
  await row("Weekly product sync").click();
  await page.locator(".turn").first().waitFor();
  check("without folders the sidebar has one quiet line", (await page.locator(".folder-row").count()) === 0 && (await page.locator(".folder-new").count()) === 1);
  check("without folders the meeting has no folder chip", (await page.locator(".folder-chip").count()) === 0);
  await shoot(page, "1-no-folders-light");
  if (shots) {
    const dark = await openPage("dark");
    await dark.locator("[data-meeting]").filter({ hasText: "Weekly product sync" }).click();
    await dark.locator(".turn").first().waitFor();
    await shoot(dark, "1-no-folders-dark");
    await dark.context().close();
  }

  // The first folder says what changes.
  await page.locator(".folder-new").click();
  await page.getByRole("dialog").waitFor();
  check("the first folder explains the change", await page.getByText("From now on, a folder decides").isVisible());
  await page.getByLabel("Name", { exact: true }).fill("Work");
  await until("the accounts", () => page.locator("#folder-account").isEnabled());
  const options = await page.locator("#folder-account option").allInnerTexts();
  check("the accounts show their email", options.join("|") === "No Claude|maya@example.org|maya@example.com (Org Example)", options.join("|"));
  check("a new folder starts with No Claude", (await page.locator("#folder-account").inputValue()) === "none");
  await page.locator("#folder-account").selectOption({ index: 2 });
  await page.getByLabel(/Put a meeting here/).fill("example.com");
  await shoot(page, "2-first-folder-light");
  await page.getByRole("button", { name: "Create folder" }).click();
  await page.getByText("Sort the meetings you already have?").waitFor();
  check("new rules offer to sort the old meetings", await page.getByText("2 meetings in Not sorted have an invite").isVisible());
  await page.getByRole("button", { name: "Sort 2 meetings" }).click();
  await moved(`Work/${file("Pricing workshop")}`);
  await until("the count", async () => (await count("Work")) === "2");
  check("the counts follow", (await count("All meetings")) === "7" && (await count("Not sorted")) === "5");
  await toast().getByText("Undo").click();
  await until("undo", () => files().every((f) => !f.includes("/")));
  check("one Undo puts all of them back", true);

  // A second folder, by the keyboard alone.
  await page.locator(".folder-new").focus();
  await page.keyboard.press("Enter");
  await page.keyboard.type("Personal");
  await until("the accounts", () => page.locator("#folder-account").isEnabled());
  await page.locator("#folder-account").selectOption({ index: 1 });
  await page.keyboard.press("Tab");
  await page.getByRole("button", { name: "Create folder" }).focus();
  await page.keyboard.press("Enter");
  await place("Personal").waitFor();
  // It opens when the list of meetings is read again.
  const opened = async () => (await place("Personal").getAttribute("class")).includes("selected");
  await until("the new folder opens", opened).catch(() => {});
  check("a new folder opens", await opened());
  await page.locator(".folder-open").first().click();
  // A click on a folder leaves the open meeting (D140).
  await page.locator(".page-home").waitFor();
  await row("Weekly product sync").click();
  await page.locator(".turn").first().waitFor();

  // Drag one meeting, then several.
  const drag = async (title, to) => {
    const a = await row(title).boundingBox();
    const b = await place(to).boundingBox();
    await page.mouse.move(a.x + 40, a.y + 12);
    await page.mouse.down();
    await page.mouse.move(a.x + 60, a.y + 20, { steps: 3 });
    await page.mouse.move(b.x + 50, b.y + b.height / 2, { steps: 8 });
  };
  await drag("Weekly product sync", "Work");
  check("the target of a drag lights up", (await place("Work").getAttribute("class")).includes("drop"));
  await page.mouse.up();
  await moved(`Work/${file("Weekly product sync")}`);
  check("the open meeting stays open after its move", (await page.locator(".title-input").inputValue()) === "Weekly product sync");
  await page.locator(".folder-chip").getByText("Work").waitFor();
  check("a drag shows the folder on the meeting", true);
  // The folder is a part of the line with the facts, and only its square has a colour (D107).
  const color = (sel) => page.locator(sel).first().evaluate((el) => getComputedStyle(el).color);
  check("the folder is in the line with the date", (await page.locator(".meta-parts > .folder-part").count()) === 1);
  check("the name of a folder has the colour of the line", (await color(".folder-chip-name")) === (await color(".meta-parts")));
  await row("Design review").click({ modifiers: ["Meta"] });
  await row("Hiring sync").click({ modifiers: ["Shift"] });
  const picked = await page.locator(".picked-bar span").innerText();
  check("⌘-click and Shift-click pick several", picked === "4 selected", picked);
  await drag("Customer call", "Work");
  await page.mouse.up();
  await moved(`Work/${file("Hiring sync")}`);
  await until("the count", async () => (await count("Work")) === "5");
  check("a drag moves all the picked meetings", true);
  await drag("Quarterly planning", "Personal");
  await page.keyboard.press("Escape");
  await page.mouse.up();
  check("Escape ends a drag", files().includes(file("Quarterly planning")) && (await page.locator(".drag-ghost").count()) === 0);

  // A rename offers the people of this meeting only, never those of another one (D107, D112).
  await row("Pricing workshop").click();
  await page.locator(".turn").first().waitFor();
  await page.locator(".speakers .chip").first().click();
  await page.locator(".popover").waitFor();
  const own = MEETINGS.find((m) => m.title.startsWith("Pricing workshop")).people;
  const offered = await page.locator(".name-choice").allInnerTexts();
  check("a rename offers the people of this meeting only", offered.includes("Sam") && offered.every((n) => n === "Sam" || own.includes(n)), offered.join("|"));
  await page.keyboard.press("Escape");

  // The menu, by the pointer and by the keyboard.
  await row("Quarterly planning").click({ button: "right" });
  await menuItem("Personal").click();
  await moved(`Personal/${file("Quarterly planning")}`);
  check("the right-click menu moves a meeting", true);
  await row("Pricing workshop").focus();
  await page.keyboard.press("Meta+Shift+M");
  await page.locator(".move-menu").waitFor();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await moved(`Personal/${file("Pricing workshop")}`);
  check("the keyboard moves a meeting", true);
  await row("Design review").click();
  // The message names its meeting, because another one is open now. It goes when the meeting
  // moves again, here with no click in this window.
  const told = await toast().innerText();
  check("the message about a move names the meeting", told.startsWith("Moved “Pricing workshop” to Personal."), told);
  const pricing = (at) => path.join(meetings, at, file("Pricing workshop"));
  await backend("move_meetings", { paths: [pricing("Personal")], to: "" });
  await until("the old message is gone", async () => (await page.locator(".toast").count()) === 0);
  check("the message goes when the meeting moves again", true);
  await backend("move_meetings", { paths: [pricing("")], to: (await backend("folders_state")).folders.find((f) => f.name === "Personal").id });
  await until("the count", async () => (await count("Personal")) === "2");
  await page.locator(".folder-chip").click();
  await page.locator(".move-menu").waitFor();
  await shoot(page, "3-meeting-and-menu-light");
  await menuItem("Hide").click();
  await moved(`Hidden/${file("Design review: onboarding")}`);
  await until("the count", async () => (await count("Hidden")) === "1");
  check("a hidden meeting leaves the list", (await row("Design review").count()) === 0 && (await count("All meetings")) === "6");

  // Search: in the chosen folder, or with one click everywhere but Hidden, with the folder of
  // each hit.
  await place("Personal").locator(".folder-open").click();
  await page.locator(".search input").fill("beta");
  await page.getByRole("button", { name: "Search everywhere" }).click();
  await page.locator(".row-where").first().waitFor();
  check("a search says the folder of a hit", (await row("Weekly product sync").locator(".row-where").innerText()).trim() === "Work");
  await shoot(page, "4-search-light");
  await page.locator(".search input").fill("single-column");
  await page.locator(".list-empty").waitFor();
  check("a search finds no hidden meeting", (await page.locator("[data-meeting]").count()) === 0);
  await page.locator(".search input").fill("");
  await place("Hidden").locator(".folder-open").click();
  await row("Design review").click({ button: "right" });
  await menuItem("Unhide").click();
  await moved(`Work/${file("Design review: onboarding")}`);
  check("Unhide puts it back in its folder", true);

  // Notes that are being typed go along with a move.
  await page.locator(".folder-open").first().click();
  await row("Weekly product sync").click();
  const notes = page.locator(".your-notes textarea");
  await notes.click();
  await page.keyboard.press("Control+End");
  await notes.evaluate((el) => el.setSelectionRange(el.value.length, el.value.length));
  await page.keyboard.type("\n- typed just before the move");
  await page.locator(".folder-chip").click();
  await menuItem("Personal").click();
  await moved(`Personal/${file("Weekly product sync")}`);
  await until("the notes", () => fs.readFileSync(path.join(meetings, "Personal", file("Weekly product sync")), "utf8").includes("- typed just before the move"));
  check("notes that are being typed go along", (await notes.inputValue()).includes("typed just before the move"));

  // Ask: one folder, one account.
  await place("Work").locator(".folder-open").click();
  await page.locator(".ask-bar").click();
  await until("Ask is ready", () => page.locator(".ask-compose textarea").isEnabled());
  check("Ask names the folder and the account", await page.getByText("Across the meetings in “Work”, with maya@example.com").isVisible());
  await page.locator(".ask-compose textarea").fill("What is open?");
  await page.keyboard.press("Enter");
  await page.getByText("Answer from maya@example.com.").waitFor();
  await page.locator(".folder-open").first().click();
  await row("Weekly product sync").click();
  await page.getByRole("radio", { name: "This meeting" }).click();
  await until("Ask is ready", () => page.locator(".ask-compose textarea").isEnabled());
  await page.locator(".ask-compose textarea").fill("What did we decide?");
  await page.keyboard.press("Enter");
  await page.getByText("Answer from maya@example.org.").waitFor();
  const seen = calls();
  check("each question went to the account of its folder", seen.length === 2 && seen[0].account === "maya@example.com" && seen[0].cwd.endsWith("Work") && seen[1].account === "maya@example.org" && seen[1].cwd.endsWith("Personal"), JSON.stringify(seen));
  await shoot(page, "5-ask-light");
  await page.locator(".folder-chip").click();
  await menuItem("Not sorted").click();
  await moved(file("Weekly product sync"));
  await page.locator(".ask-bar").click(); // the click on the chip closed Ask
  await page.getByText("This meeting is in no folder").waitFor();
  check("Ask closes for a meeting in Not sorted", await page.locator(".ask-compose textarea").isDisabled());
  await page.keyboard.press("Escape");

  // Settings: who is who. Then the account changes, and the folder says so.
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("navigation", { name: "Settings sections" }).getByRole("button", { name: "Summaries", exact: true }).click();
  await page.getByRole("heading", { name: "Claude accounts" }).waitFor();
  await page.locator(".set-row").filter({ hasText: "maya@example.com" }).getByText("Work", { exact: true }).waitFor();
  check("Settings names each account and its folders", true);
  await page.getByRole("heading", { name: "Claude accounts" }).scrollIntoViewIfNeeded();
  await shoot(page, "6-settings-light");
  await page.keyboard.press("Escape");
  fs.writeFileSync(path.join(home, ".claude-work", "who"), "someone@example.net\n\n");
  await place("Work").hover();
  await place("Work").locator(".folder-edit").click();
  await page.getByText("Claude is now signed in as someone@example.net").waitFor();
  check("a changed sign-in is visible on the folder", true);
  fs.writeFileSync(path.join(home, ".claude-work", "who"), "maya@example.com\nExample\n");

  // Delete: the meetings go to Not sorted.
  await page.getByRole("button", { name: "Delete folder…" }).click();
  await until("the folder is gone", async () => !fs.existsSync(path.join(meetings, "Work")) && (await place("Work").count()) === 0);
  // The list of meetings comes a moment after the list of folders.
  await until("the new count", async () => (await count("Not sorted")) === "5").catch(() => {});
  check("a deleted folder leaves its meetings in Not sorted", files().length === 7 && (await count("Not sorted")) === "5", files().join(", "));
  const known = page.__errors.filter((e) => !/no Claude account can read it/.test(e));
  check("no command failed on the way", known.length === 0, known.join(" | "));

  if (shots) {
    // The same library in dark, with the two folders filled.
    const work = await backend("create_folder", { name: "Work", color: "clay" });
    await backend("set_folder_claude", { id: work.id, account: { config_dir: path.join(home, ".claude-work") } });
    const list = await backend("list_meetings");
    const at = (re) => list.filter((m) => re.test(m.title)).map((m) => m.path);
    await backend("move_meetings", { paths: at(/Weekly|Design|Customer|Quarterly/), to: work.id });
    const dark = await openPage("dark");
    await dark.locator("[data-meeting]").filter({ hasText: "Weekly product sync" }).click();
    await dark.locator(".turn").first().waitFor();
    await shoot(dark, "7-meeting-dark");
    await dark.locator("[data-meeting]").filter({ hasText: "Quarterly planning" }).click({ button: "right" });
    await shoot(dark, "8-menu-dark");
    await dark.keyboard.press("Escape");
    await dark.locator(".folder-row").filter({ hasText: "Work" }).hover();
    await dark.locator(".folder-row").filter({ hasText: "Work" }).locator(".folder-edit").click();
    await until("the accounts", () => dark.locator("#folder-account").isEnabled());
    await shoot(dark, "9-folder-settings-dark");
    await dark.keyboard.press("Escape");
    await dark.locator(".ask-bar").click();
    await dark.getByRole("radio", { name: "This meeting" }).click();
    await until("Ask is ready", () => dark.locator(".ask-compose textarea").isEnabled());
    await dark.locator(".ask-compose textarea").fill("What did we decide?");
    await dark.keyboard.press("Enter");
    await dark.getByText("Answer from maya@example.com.").waitFor();
    await shoot(dark, "10-ask-dark");
  }
} catch (e) {
  failures.push(String(e));
  console.log("FAIL", e);
  for (const ctx of browser.contexts()) for (const p of ctx.pages()) if (shots) await p.screenshot({ path: path.join(shots, "failure.png") }).catch(() => {});
} finally {
  await browser.close();
  for (const p of procs) p.kill();
  await new Promise((r) => setTimeout(r, 300));
  fs.rmSync(base, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}
console.log(`\n${passed} passed, ${failures.length} failed`);
process.exit(failures.length ? 1 : 0);

async function openPage(scheme) {
  const ctx = await browser.newContext({ viewport: { width: 1180, height: 760 }, deviceScaleFactor: 2, colorScheme: scheme });
  const page = await ctx.newPage();
  page.__errors = [];
  page.on("pageerror", (e) => page.__errors.push(String(e)));
  await page.route(`${bridge}/invoke`, async (route) => {
    const { cmd } = JSON.parse(route.request().postData() || "{}");
    if (cmd === "list_voices") return route.fulfill({ status: 200, headers: { "Access-Control-Allow-Origin": "*" }, body: JSON.stringify({ ok: true, value: [] }) });
    // The page can close while a command runs.
    const response = await route.fetch().catch(() => null);
    if (!response) return;
    const body = await response.json().catch(() => ({ ok: true }));
    if (!body.ok) page.__errors.push(`${cmd}: ${body.error}`);
    await route.fulfill({ response }).catch(() => {});
  });
  await page.addInitScript(`window.__E2E_BRIDGE__ = "${bridge}";`);
  await page.addInitScript({ path: path.join(root, "scripts/e2e/bridge-shim.js") });
  await page.goto(`http://localhost:${port.ui}`);
  await page.locator("[data-meeting]").first().waitFor({ timeout: 15000 });
  return page;
}

async function shoot(page, name) {
  if (!shots) return;
  fs.mkdirSync(shots, { recursive: true });
  await page.waitForTimeout(250);
  await page.screenshot({ path: path.join(shots, `${name}.png`), animations: "disabled" });
}
