// The calendars in the real UI (D118): headless WebKit and the real backend (`margin --dev
// serve`) in a sandbox. A server in this script stands in for every provider: a Google link, an
// Outlook link, and Google's sign-in and Calendar API. Nothing reaches the internet.
//
//   bun run build && (cd src-tauri && cargo build)
//   scripts/e2e/make-fixtures.sh /tmp/margin-fixtures
//   node scripts/e2e/calendar.mjs --simulate /tmp/margin-fixtures/call.wav \
//     --seed-models /tmp/margin-fixtures/models [--shots <dir>]
//
// It goes through setup, adds three calendars, chooses folders, takes the offer of one of two
// meetings that start now, and waits until the recording is in the right folder with the right
// title. Then it records by hand, and answers "Is this Weekly review?" during a recording and
// after one. At the end it looks for each secret in every file of the sandbox, in the events of the
// backend and in the page. Every secret has the word SECRET in it.
//
// On macOS a fake `calendar-events` sits beside a copy of the binary, so the real calendar is
// never read. The bridge refuses the calendars of the Mac, and it opens no browser: this script
// does what the user does there.
import { webkit } from "playwright";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const argv = process.argv.slice(2);
const opt = (k) => (argv.includes(k) ? path.resolve(argv[argv.indexOf(k) + 1]) : null);
const [shots, simulate, seed] = [opt("--shots"), opt("--simulate"), opt("--seed-models")];
if (!simulate || !seed) throw new Error("usage: calendar.mjs --simulate <call.wav> --seed-models <dir> [--shots <dir>]");
const exe = process.platform === "win32" ? ".exe" : "";
const port = { bridge: process.env.E2E_BRIDGE_PORT || "4665", ui: process.env.E2E_UI_PORT || "4294" };
const bridge = `http://127.0.0.1:${port.bridge}`;

const base = fs.mkdtempSync(path.join(os.tmpdir(), "margin-calendar-"));
const home = path.join(base, "home");
const meetings = path.join(home, "Documents", "Meetings");
const margin = path.join(base, "margin");
fs.mkdirSync(path.join(base, "bin"), { recursive: true });
fs.mkdirSync(home, { recursive: true });
fs.cpSync(seed, path.join(margin, "state/models"), { recursive: true, dereference: true });

// ---------------------------------------------------------------- the providers

const minute = Math.floor(Date.now() / 60000) * 60000;
const stamp = (ms) => new Date(ms).toISOString().replace(/[-:]|\.\d+/g, "");
const vevent = (title, start, extra = "") => `BEGIN:VEVENT\r\nUID:${title.replace(/\W/g, "")}@example.com\r\nSUMMARY:${title}\r\nDTSTART:${stamp(start)}\r\nDTEND:${stamp(start + 30 * 60000)}\r\n${extra}END:VEVENT\r\n`;
const people = "ATTENDEE;CN=Maya Chen:mailto:maya@example.com\r\nATTENDEE;CN=Daniel Okafor:mailto:daniel@example.net\r\n";
const world = { due: false, weekly: false, gone: false, revoked: [], requests: [], challenge: "", tokenError: "", scope: null };
const SCOPES = ["https://www.googleapis.com/auth/calendar.events.readonly", "https://www.googleapis.com/auth/calendar.calendarlist.readonly"];

function answer(req, url, form) {
  const p = url.pathname;
  const ics = (name, body) => [200, `BEGIN:VCALENDAR\r\nX-WR-CALNAME:${name}\r\n${body}END:VCALENDAR\r\n`];
  const later = vevent("Budget", minute + 26 * 3600000, people);
  if (p.startsWith("/calendar.google.com/")) return world.gone ? [404, ""] : ics("Team calendar", later);
  if (p.startsWith("/outlook.office365.com/")) return ics("Calendar", later + (world.due ? vevent("Design review", minute, people) : "") + (world.weekly ? vevent("Weekly review", minute, people) : ""));
  if (p.endsWith("/sign-in-page")) return [200, "<!doctype html><title>Sign in</title>"];
  if (p === "/oauth2.googleapis.com/token") {
    if (world.tokenError) return [400, JSON.stringify({ error: world.tokenError })];
    if (form.get("grant_type") === "authorization_code") {
      const hash = createHash("sha256").update(form.get("code_verifier")).digest("base64url");
      if (hash !== world.challenge || form.get("client_secret") !== "SECRET-client") return [400, JSON.stringify({ error: "invalid_grant" })];
    }
    return [200, JSON.stringify({ access_token: "SECRET-access", refresh_token: "SECRET-refresh", expires_in: 3599, scope: world.scope ?? SCOPES.join(" ") })];
  }
  if (p === "/oauth2.googleapis.com/revoke") return world.revoked.push(form.get("token")), [200, "{}"];
  if (req.headers.authorization !== "Bearer SECRET-access") return [401, "{}"];
  if (p.endsWith("/calendarList")) {
    return [200, JSON.stringify({ items: [
      { id: "maya@example.com", summary: "maya@example.com", primary: true, accessRole: "owner" },
      { id: "house@group.calendar.google.com", summary: "House", accessRole: "owner" },
      { id: "sam@example.com", summary: "Sam Patel", accessRole: "reader" },
    ] })];
  }
  const time = (ms) => ({ dateTime: new Date(ms).toISOString() });
  const call = { status: "confirmed", summary: "Hiring", iCalUID: "hiring@google.com", start: time(minute), end: time(minute + 1800000), hangoutLink: "https://meet.google.com/abc-defg-hij" };
  // The same meeting as in the Outlook link. It must be one offer.
  const copy = { status: "confirmed", summary: "Design review", iCalUID: "Designreview@example.com", start: time(minute), end: time(minute + 1800000), attendees: [{ email: "maya@example.com", displayName: "Maya Chen" }] };
  return [200, JSON.stringify({ items: world.due && p.includes("maya") ? [call, copy] : [] })];
}

const provider = http.createServer((req, res) => {
  let body = "";
  req.on("data", (d) => (body += d));
  req.on("end", () => {
    const url = new URL(req.url, "http://x");
    world.requests.push(`${req.method} ${url.pathname}`);
    const [status, text] = answer(req, url, new URLSearchParams(body));
    res.writeHead(status).end(text);
  });
});
await new Promise((r) => provider.listen(0, "127.0.0.1", r));

// ---------------------------------------------------------------- the app

const built = path.join(process.env.CARGO_TARGET_DIR || path.join(root, "src-tauri/target"), "debug");
let bin = path.join(built, `margin${exe}`);
if (process.platform === "darwin") {
  bin = path.join(base, "bin", "margin");
  fs.copyFileSync(path.join(built, "margin"), bin);
  fs.writeFileSync(path.join(base, "bin", "calendar-events"), `#!/bin/sh\necho "$*" >> '${path.join(base, "helper-calls")}'\nexit 2\n`, { mode: 0o755 });
}
/** The programs with an open microphone, in place of the real ones (calldetect.rs). */
const calls = path.join(base, "calls.txt");
const env = {
  ...process.env, HOME: home, USERPROFILE: home, APPDATA: path.join(home, "AppData", "Roaming"), LOCALAPPDATA: path.join(home, "AppData", "Local"), MARGIN_HOME: margin,
  MARGIN_SIMULATE_CAPTURE: simulate, MARGIN_ROLLING_PIECE_SECS: "8", MARGIN_LOG: "trace,ureq=trace,h2=off",
  MARGIN_SIMULATE_CALLS: calls, MARGIN_CALENDAR_FAKE: `127.0.0.1:${provider.address().port}`, MARGIN_CALENDAR_EVERY_MS: "700",
  MARGIN_GOOGLE_CLIENT_ID: "test-client", MARGIN_GOOGLE_CLIENT_SECRET: "SECRET-client",
};
for (const k of Object.keys(env)) if (/^(CLAUDE|ANTHROPIC)/i.test(k)) delete env[k];
env.PATH = ["/usr/bin", "/bin"].join(path.delimiter);
let printed = "";
const app = spawn(bin, ["--dev", "serve", port.bridge], { env, stdio: ["ignore", "pipe", "pipe"] });
for (const s of [app.stdout, app.stderr]) s.on("data", (d) => (printed += d));
const ui = spawn(process.execPath, [path.join(root, "node_modules/vite/bin/vite.js"), "preview", "--host", "127.0.0.1", "--port", port.ui, "--strictPort"], { cwd: root, stdio: ["ignore", "ignore", "pipe"] });
let uiErrors = "";
ui.stderr.on("data", (d) => (uiErrors += d));
ui.on("exit", (code) => { if (code) console.log(`the UI server ended with ${code}: ${uiErrors.slice(0, 600)}`); });

let passed = 0;
const failures = [];
const wrong = [];
async function check(name, run) {
  try {
    await run();
    passed++;
    console.log(`ok   ${name}`);
  } catch (e) {
    failures.push(name);
    console.log(`FAIL ${name}: ${String(e.message ?? e).split("\n").slice(0, 6).join(" | ")}`);
    if (shots) await page.screenshot({ path: path.join(shots, `FAIL-${failures.length}.png`) }).catch(() => {});
    // Each check goes on from the one before it.
    if (wrong.length) console.log(`     page errors: ${wrong.join(" | ")}`);
    await finish();
  }
}
const assert = (ok, what) => { if (!ok) throw new Error(what); };
const slashed = (file) => file.split(path.sep).join("/");
async function backend(cmd, args = {}) {
  const r = await (await fetch(`${bridge}/invoke`, { method: "POST", body: JSON.stringify({ cmd, args }) })).json();
  if (!r.ok) throw new Error(`${cmd}: ${r.error}`);
  return r.value;
}
async function until(what, look, tries = 150) {
  for (let i = 0; i < tries; i++) {
    const v = await Promise.resolve().then(look).catch(() => null);
    if (v) return v;
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`timed out: ${what}`);
}
/** Every event of the backend, to search at the end and to find the page that opens. */
const events = [];
let listening = true;
await until("the bridge", () => fetch(`${bridge}/latest`).then((r) => r.ok));
await until("the UI", () => fetch(`http://127.0.0.1:${port.ui}/`).then((r) => r.ok));
(async () => {
  while (listening) {
    const since = events.at(-1)?.seq ?? 0;
    const got = await fetch(`${bridge}/events?since=${since}`).then((r) => r.json()).catch(() => []);
    events.push(...got);
  }
})();

const browser = await webkit.launch();
// WebKit on Windows says that it is a Mac, so the page would show the keys and words of the Mac.
const agent = process.platform === "win32" ? { userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15" } : {};
const appName = process.platform === "win32" ? "Margin Notes" : "Margin"; // APP_NAME in src/platform.ts
const page = await browser.newPage({ viewport: { width: 1100, height: 780 }, deviceScaleFactor: 2, ...agent });
page.setDefaultTimeout(15000);
page.on("pageerror", (e) => wrong.push(e.message));
await page.addInitScript(`window.__E2E_BRIDGE__ = ${JSON.stringify(bridge)};`);
await page.addInitScript({ path: path.join(root, "scripts/e2e/bridge-shim.js") });
if (shots) fs.mkdirSync(shots, { recursive: true });
async function shot(name) {
  if (!shots) return;
  for (const colorScheme of ["light", "dark"]) {
    await page.emulateMedia({ colorScheme });
    await page.waitForTimeout(250);
    await page.screenshot({ path: path.join(shots, `${name}-${colorScheme}.png`) });
  }
  await page.emulateMedia({ colorScheme: "light" });
}
const button = (name) => page.getByRole("button", { name, exact: true });
const settings = page.getByRole("region", { name: "Settings" });
const row = (label) => page.getByRole("list", { name: "Your calendars" }).locator(":scope > li").filter({ hasText: label });

const GOOGLE_LINK = "https://calendar.google.com/calendar/ical/team%40example.com/private-SECRET1234567890/basic.ics";
const OUTLOOK_LINK = "webcal://outlook.office365.com/owa/calendar/SECRETabcdefghijkl@example.com/SECRETmnopqrstuv/calendar.ics";

/** The user in the browser: open Google's page, and go back to Margin with an answer. */
async function browserAnswers(reply) {
  const seen = events.length;
  return async () => {
    const opened = await until("the sign-in page", () => events.slice(seen).find((e) => e.event === "open-url"));
    const url = new URL(opened.payload);
    const q = url.searchParams;
    assert(url.pathname === "/accounts.google.com/o/oauth2/v2/auth" && q.get("scope") === SCOPES.join(" ") && q.get("code_challenge_method") === "S256", `the page is ${url.pathname}`);
    world.challenge = q.get("code_challenge");
    return (await fetch(`${q.get("redirect_uri")}/?state=${q.get("state")}&${reply}`)).text();
  };
}

await page.goto(`http://127.0.0.1:${port.ui}/`);

// ---------------------------------------------------------------- setup

await check("setup: the calendar is one step, and it can be skipped", async () => {
  await page.locator(".ob-step input").first().fill("Owner Person");
  await button("Continue").click();
  for (const step of ["Setup", "Permissions", "Summaries"]) {
    await page.locator(".ob-steps li.now", { hasText: step }).waitFor();
    await button("Continue").click();
  }
  await page.getByRole("heading", { name: "Add your calendar?" }).waitFor();
  await page.waitForTimeout(400);
  await shot("setup-1-calendar");
  assert(!(await backend("calendar_state")).on, "the calendar is on before the user chose it");
  assert(await button("Continue").isEnabled(), "the step cannot be skipped");
});
await check("setup: a link that is wrong says why, and nothing is saved", async () => {
  await button("Add a calendar link").click();
  const link = page.getByRole("textbox", { name: "Calendar link" });
  for (const [text, says] of [
    ["http://calendar.example.com/a.ics", `This is not a calendar link that ${appName} can use. It starts with https:// or webcal://.`],
    ["https://calendar.example.com/sign-in-page", "This link leads to a web page and not to a calendar. Copy the private link, which often ends in .ics."],
  ]) {
    await link.fill(text);
    // Enter adds the link here, and does not go to the next step.
    await link.press("Enter");
    await page.getByRole("alert").filter({ hasText: says }).waitFor();
  }
  await shot("setup-2-wrong-link");
  assert((await backend("calendar_state")).sources.length === 0, "a wrong link is saved");
});
await check("setup: a good link is added, and setup finishes", async () => {
  await page.getByRole("textbox", { name: "Calendar link" }).fill(GOOGLE_LINK);
  await button("Add").click();
  await page.getByText("Team calendar is added.").waitFor();
  await shot("setup-3-added");
  await button("Continue").click();
  await page.getByText("You're ready.").waitFor();
  await page.getByRole("button", { name: /^Start using/ }).click();
  await page.locator(".sidebar").first().waitFor();
});

// ---------------------------------------------------------------- settings

await check("settings: the calendar has one page, with the source and its state", async () => {
  await backend("create_folder", { name: "Work", color: "blue" });
  await backend("create_folder", { name: "Home", color: "green" });
  await page.reload();
  await page.locator(".sidebar").first().waitFor();
  await page.keyboard.press(process.platform === "win32" ? "Control+," : "Meta+,");
  await button("Calendar").click();
  await settings.getByRole("switch", { name: /Start notes from my calendar/ }).waitFor();
  await row("Team calendar").getByText(/Google link\. Updated/).waitFor();
  assert((await settings.getByText("Start notes from my calendar").count()) === 1, "the switch is there twice");
});
await check("settings: several links from any provider", async () => {
  await button("Add a calendar link").click();
  await shot("settings-1-add-link");
  await page.getByRole("textbox", { name: "Calendar link" }).fill(OUTLOOK_LINK);
  await page.getByRole("textbox", { name: "Name of the calendar" }).fill("Office");
  await button("Add").click();
  await row("Office").getByText(/Outlook link\. Updated just now\./).waitFor();
  await button("Add a calendar link").click();
  await page.getByRole("textbox", { name: "Calendar link" }).fill(OUTLOOK_LINK);
  await button("Add").click();
  await page.getByRole("alert").filter({ hasText: "This calendar is already here." }).waitFor();
  await button("Cancel").click();
});
await check("settings: a no at Google is one plain sentence", async () => {
  await settings.getByText(`Google shows a warning page first, because it has not checked ${appName} yet.`).waitFor();
  const reply = await browserAnswers("error=access_denied");
  await button("Add Google account").click();
  await settings.getByText(`Finish in your browser. If your company blocks ${appName}, add a calendar link.`).waitFor();
  await shot("settings-2-sign-in-waits");
  await reply();
  await page.getByRole("alert").filter({ hasText: "Google gave no access, because you did not allow it." }).waitFor();
});
await check("settings: Cancel ends a sign-in without an error", async () => {
  await button("Add Google account").click();
  await button("Cancel").click();
  await button("Add Google account").waitFor();
  assert((await settings.locator(".cal-problem").count()) === 0, "an error after Cancel");
});
await check("settings: a Google account shows its calendars, and only the own ones have a tick", async () => {
  const reply = await browserAnswers("code=SECRET-code");
  await button("Add Google account").click();
  const seen = await reply();
  assert(seen.includes(`You can close this page and go back to ${appName}.`), seen);
  const account = row("maya@example.com");
  await account.getByText(/Google account\. Updated just now\./).waitFor();
  assert(await account.getByRole("checkbox", { name: "House" }).isChecked(), "an own calendar has no tick");
  assert(!(await account.getByRole("checkbox", { name: "Sam Patel" }).isChecked()), "the calendar of a colleague has a tick");
});
await check("settings: a calendar has a folder", async () => {
  await row("Office").getByRole("combobox", { name: "Put meetings of Office in" }).selectOption({ label: "Work" });
  await row("maya@example.com").getByRole("combobox", { name: "Put meetings of maya@example.com in" }).selectOption({ label: "Home" });
  await row("maya@example.com").getByRole("combobox", { name: "Put meetings of House in" }).selectOption({ label: "No folder" });
  await until("the choices", async () => {
    const [team, office, maya] = (await backend("calendar_state")).sources;
    return team.calendars[0].folder === "invites" && office.calendars[0].folder.startsWith("folder:") && maya.calendars.map((c) => c.folder.split(":")[0]).join() === "folder,none,invites";
  });
  await shot("settings-3-calendars");
});
await check("settings: a link that stopped working says so, and a new link repairs it", async () => {
  world.gone = true;
  await backend("refresh_calendars");
  await row("Team calendar").getByText("This link no longer works. Copy it again from your calendar.").waitFor();
  await shot("settings-4-link-ended");
  const before = events.filter((e) => e.event === "notify").length;
  await backend("refresh_calendars");
  await until("the notification", () => events.filter((e) => e.event === "notify").length === before + 1);
  const notice = events.filter((e) => e.event === "notify").at(-1).payload;
  assert(notice.title === "A calendar link stopped working" && notice.body === `${appName} gets no new meetings from “Team calendar”. Look at Calendar in Settings.`, JSON.stringify(notice));
  await backend("refresh_calendars");
  await page.waitForTimeout(1500);
  assert(events.filter((e) => e.event === "notify").length === before + 1, "the notification came again");
  world.gone = false;
  await button("Paste a new link").click();
  await page.getByRole("textbox", { name: "Calendar link" }).fill(GOOGLE_LINK.replace("1234", "9999"));
  await button("Use this link").click();
  await row("Team calendar").getByText("Google link. Updated just now.").waitFor();
  await row("Team calendar").getByText("no longer works").waitFor({ state: "detached" });
});
await check("settings: the calendars of the Mac need the app, so the bridge refuses them", async () => {
  if (process.platform !== "darwin") return;
  await settings.locator(".set-row").filter({ hasText: "Calendars on this Mac" }).getByRole("button", { name: "Add from this Mac" }).click();
  await settings.getByText("The QA bridge cannot ask for Calendars access. Turn this on in the Margin app.").waitFor();
});
await check("settings: a narrow window has room for all of it", async () => {
  await page.setViewportSize({ width: 520, height: 780 });
  await page.waitForTimeout(300);
  const wide = await page.evaluate(() => document.querySelector(".page-settings").scrollWidth - document.querySelector(".page-settings").clientWidth);
  assert(wide <= 0, `the page is ${wide} px too wide`);
  await shot("settings-5-narrow");
  await page.setViewportSize({ width: 1100, height: 780 });
  await page.keyboard.press("Escape");
});

// ---------------------------------------------------------------- the offer

await check("two meetings at one time are both offered, each once", async () => {
  world.due = true;
  await backend("refresh_calendars");
  await page.getByRole("button", { name: "Record call: Design review" }).waitFor();
  await page.getByRole("button", { name: "Record call: Hiring" }).waitFor();
  await page.waitForTimeout(2500);
  assert((await page.locator(".call-offer").count()) === 2, `${await page.locator(".call-offer").count()} offers`);
  const offered = events.filter((e) => e.event === "calendar-upcoming").flatMap((e) => e.payload);
  assert(offered.length === 2 && offered.every((o) => Object.keys(o).sort().join() === "end,id,start,title"), JSON.stringify(offered));
  // The two can arrive in two rounds. Then each has a notification of its own.
  const notices = events.filter((e) => e.event === "notify" && /start/i.test(`${e.payload.title} ${e.payload.body}`)).map((e) => `${e.payload.title}: ${e.payload.body}`).sort();
  assert(/^2 meetings start now: .*Open Margin( Notes)? to choose one\.$/.test(notices.join("|")) || notices.length === 2, notices.join("|"));
  assert(!(await backend("recorder_view")).recording, "it records by itself");
  await shot("offer-1-two-meetings");
  await page.setViewportSize({ width: 520, height: 780 });
  await page.waitForTimeout(300);
  await shot("offer-2-narrow");
  await page.setViewportSize({ width: 1100, height: 780 });
});
await check("a call that starts with an offered meeting gets no second message", async () => {
  fs.writeFileSync(calls, process.platform === "win32" ? "Zoom.exe\n" : "us.zoom.xos\n");
  await page.waitForTimeout(12500); // the call detector looks every 5 s, and asks on the second look
  assert(!events.some((e) => e.event === "call-detected" || e.payload?.call_app), "the call suggestion came too");
  const log = printed + fs.readFileSync(path.join(margin, "state/logs/margin.log"), "utf8");
  assert(log.includes("so the call suggestion stays quiet"), "the call detector did not see the call");
  assert((await page.locator(".call-banner").count()) === 1 && (await page.locator(".call-offer").count()) === 2, "not one message with the two offers");
});
await check("Record call starts a recording with the title of the meeting", async () => {
  await page.getByRole("button", { name: "Record call: Hiring" }).click();
  const view = await until("the recording", async () => { const v = await backend("recorder_view"); return v.recording && v; });
  assert(view.title === "Hiring" && view.kind === "call", JSON.stringify(view));
  assert((await page.locator(".call-offer").count()) === 0, "the offer stays");
  await page.waitForTimeout(6000);
});
await check("the meeting is in the folder of its calendar", async () => {
  await backend("stop_recording", { notes: null, title: null });
  const file = await until("the meeting in Home", () => fs.readdirSync(path.join(meetings, "Home")).find((f) => f.endsWith(".md")), 600);
  // The name is there a moment before the text.
  const text = await until("the text", () => fs.readFileSync(path.join(meetings, "Home", file), "utf8"));
  assert(/^title: ['"]?Hiring/m.test(text) && /^calendar_event: ['"]?Hiring/m.test(text), text.slice(0, 600));
});

// ---------------------------------------------------------------- a start by hand

const question = page.getByRole("group", { name: "Which meeting is this?" });
// The answer of Start is late and older than the event with the question, as on a busy
// computer. The question must stay.
await page.route(`${bridge}/invoke`, async (route) => {
  if (JSON.parse(route.request().postData() || "{}").cmd !== "start_recording") return route.fallback();
  const response = await route.fetch();
  await new Promise((r) => setTimeout(r, 1500));
  // Each question that goes away from now on is counted.
  await page.evaluate(() => {
    window.__LOST__ = 0;
    window.__WATCH__ = new MutationObserver((all) => {
      for (const m of all) for (const n of m.removedNodes) if (n.nodeType === 1 && (n.matches(".meeting-question") || n.querySelector(".meeting-question"))) window.__LOST__++;
    });
    window.__WATCH__.observe(document.body, { childList: true, subtree: true });
  });
  // The backend made this answer before it read the calendars.
  const json = await response.json();
  if (json.ok) json.value.question = null;
  await route.fulfill({ response, json });
});
/** Record by hand for some seconds. Answers with the place of the meeting when it is ready. */
async function byHand(during) {
  const before = new Set((await backend("list_meetings")).map((m) => m.path));
  await page.keyboard.press("Escape");
  await button("Record call").click();
  await question.waitFor();
  await page.waitForFunction(() => window.__LOST__ !== undefined);
  await page.waitForTimeout(300);
  assert((await page.evaluate(() => window.__LOST__)) === 0, "the late answer of Start took the question away");
  await page.evaluate(() => { window.__WATCH__.disconnect(); delete window.__LOST__; });
  await during();
  await page.waitForTimeout(5000);
  await backend("stop_recording", { notes: null, title: null });
  const meeting = await until("the meeting", async () => (await backend("list_meetings")).find((m) => !before.has(m.path) && !slashed(m.path).includes("/drafts/")), 600);
  await until("the meeting has its place", () => fs.readdirSync(path.join(margin, "drafts")).every((f) => !f.endsWith(".event")), 600);
  return (await backend("list_meetings")).find((m) => !before.has(m.path)) ?? meeting;
}
const front = (file) => fs.readFileSync(file, "utf8").split("\n---")[0];
let mine;
await check("by hand, with two meetings at that time: both are choices, and no click changes nothing", async () => {
  mine = await byHand(async () => {
    await page.getByRole("button", { name: "This one: Design review" }).waitFor();
    await page.getByRole("button", { name: "This one: Hiring" }).waitFor();
    await shot("question-1-live-two");
  });
  assert(mine.folder === "" && path.dirname(fs.realpathSync(mine.path)) === fs.realpathSync(meetings), mine.path);
  assert(!/Design review|Hiring|Maya|Daniel|calendar_event: ./.test(front(mine.path)), front(mine.path));
});
await check("the finished meeting asks too, and one click gives title, people and no folder in doubt", async () => {
  await page.locator(".sidebar").getByText(mine.title).first().click();
  await page.getByRole("button", { name: "This one: Design review" }).waitFor();
  await shot("question-2-finished-two");
  // In Office (Work) and in the account (Home): two folders, so Not sorted.
  await page.getByRole("button", { name: "This one: Design review" }).click();
  await question.waitFor({ state: "detached" });
  const text = await until("the title", () => { const t = front(mine.path); return /^title: ['"]?Design review/m.test(t) && t; });
  assert(text.includes("Maya Chen") && text.includes("Daniel Okafor") && /^calendar_event: ['"]?Design review/m.test(text), text);
  assert((await backend("list_meetings")).find((m) => m.path === mine.path).folder === "", "it left Not sorted");
});
await check("by hand, with one meeting at that time: one quiet question, and one click in the finished meeting", async () => {
  world.due = false;
  world.weekly = true;
  await backend("refresh_calendars");
  await page.getByRole("button", { name: "Record call: Weekly review" }).waitFor();
  mine = await byHand(async () => {
    await question.getByText("Is this Weekly review? Record it as this meeting, in Work.").waitFor();
    assert((await question.getByRole("button").count()) === 2, "more than one button and the dismissal");
    await shot("question-3-live-one");
    await page.setViewportSize({ width: 520, height: 780 });
    await page.waitForTimeout(300);
    await shot("question-4-live-narrow");
    await page.setViewportSize({ width: 1100, height: 780 });
  });
  assert(mine.folder === "" && !/Weekly|Maya|Daniel/.test(front(mine.path)), front(mine.path));
  await page.locator(".sidebar").getByText(mine.title).first().click();
  await question.getByText("Is this Weekly review? Save it as this meeting, in Work.").waitFor();
  await shot("question-5-finished-one");
  await question.getByRole("button", { name: "Yes" }).click();
  await question.waitFor({ state: "detached" });
  const file = await until("the meeting in Work", () => fs.readdirSync(path.join(meetings, "Work")).find((f) => f.endsWith(".md")));
  const text = await until("the text", () => front(path.join(meetings, "Work", file)));
  assert(/^title: ['"]?Weekly review/m.test(text) && text.includes("Maya Chen") && text.includes("Daniel Okafor"), text);
  await page.getByRole("textbox", { name: /title/i }).or(page.locator(".title-field, .title")).first().waitFor();
});
await check("one click during the recording gives title, people and folder", async () => {
  const inWork = () => fs.readdirSync(path.join(meetings, "Work")).filter((f) => f.endsWith(".md"));
  const before = inWork();
  mine = await byHand(async () => {
    await question.getByRole("button", { name: "Yes" }).click();
    await question.waitFor({ state: "detached" });
    await until("the title", async () => (await backend("recorder_view")).title === "Weekly review");
    await shot("question-6-live-after-yes");
  });
  // Margin forgets the event first, and moves the file a moment later.
  const file = await until("the meeting in Work", () => inWork().find((f) => !before.includes(f)));
  const text = front(path.join(meetings, "Work", file));
  assert(/^title: ['"]?Weekly review/m.test(text) && text.includes("Maya Chen") && /^calendar_event: ['"]?Weekly review/m.test(text), `${file} ${text}`);
});
await check("a dismissal ends the question for good", async () => {
  mine = await byHand(async () => {
    await question.getByRole("button", { name: "Dismiss" }).click();
    await question.waitFor({ state: "detached" });
  });
  assert(mine.folder === "" && (await backend("meeting_question", { path: mine.path })) === null, "it asks again");
});

// ---------------------------------------------------------------- the secrets

function filesWith(word) {
  const found = [];
  let files = 0;
  const stack = [base];
  while (stack.length) {
    for (const entry of fs.readdirSync(stack[0], { withFileTypes: true })) {
      const at = path.join(stack[0], entry.name);
      if (entry.isDirectory()) stack.push(at);
      else if (entry.isFile() && !at.endsWith("bin/margin") && !slashed(at).includes("/state/models/")) {
        files++;
        if (fs.readFileSync(at).includes(word) || at.includes(word)) found.push(path.relative(base, at));
      }
    }
    stack.shift();
  }
  return { files, found };
}
await check("no link and no key is in a file, a log, an event or the page", async () => {
  await page.keyboard.press(process.platform === "win32" ? "Control+," : "Meta+,");
  await button("Calendar").click();
  await row("Office").waitFor();
  // The search works: it finds what must be there.
  assert(filesWith("Team calendar").found.length > 0 && fs.readFileSync(path.join(margin, "state/logs/margin.log"), "utf8").includes("TRACE"), "the search or the log is blind");
  const { files, found } = filesWith("SECRET");
  console.log(`     searched ${files} files, ${events.length} events and ${printed.length} printed characters`);
  assert(found.length === 0, `in ${found.join(", ")}`);
  assert(!JSON.stringify(events.filter((e) => e.event !== "open-url")).includes("SECRET") && !printed.includes("SECRET"), "in an event or in the output");
  assert(!(await page.content()).includes("SECRET"), "in the page");
  assert(!JSON.stringify(events).includes("SECRET"), "in the address of the sign-in");
});
await check("Remove forgets a source here, and Google hears nothing", async () => {
  await page.evaluate(() => { window.__E2E__.answer = true; });
  await row("maya@example.com").getByText("Remove works on this").waitFor();
  await button("Remove maya@example.com").click();
  await until("one source less", async () => (await backend("calendar_state")).sources.length === 2);
  assert(world.revoked.length === 0, "the other computer is signed out");
  assert(fs.readdirSync(path.join(margin, "state/calendars")).length === 2, "its events stay");
});
await check("the switch off asks nobody and deletes the events", async () => {
  await settings.getByRole("switch", { name: /Start notes from my calendar/ }).click();
  await until("off", async () => !(await backend("calendar_state")).on);
  // The switch is saved first, and the events go a moment later.
  await until("the events are gone", () => !fs.existsSync(path.join(margin, "state/calendars")), 25);
  const before = world.requests.length;
  await backend("refresh_calendars");
  await page.waitForTimeout(1500);
  assert(world.requests.length === before, `asked: ${world.requests.slice(before).join()}`);
  await shot("settings-6-off");
});
await check("Reset removes the calendars", async () => {
  await backend("reset_app", { options: { delete_meetings: false, delete_models: false, forget_voices: false } });
  const state = await backend("calendar_state");
  assert(!state.on && state.sources.length === 0 && !fs.existsSync(path.join(margin, "calendars.json")), JSON.stringify(state));
});
await check("no page error, and the real calendar helper never ran", async () => {
  assert(wrong.length === 0, wrong.join(" | "));
  assert(!fs.existsSync(path.join(base, "helper-calls")), "the helper ran");
});

await finish();

async function finish() {
  listening = false;
  await browser.close();
  app.kill();
  ui.kill();
  provider.close();
  if (process.env.E2E_KEEP) console.log(`kept ${base}`);
  else fs.rmSync(base, { recursive: true, force: true });
  console.log(`\n${passed} passed, ${failures.length} failed`);
  process.exit(failures.length ? 1 : 0);
}
