// Attacks on the offers and the meeting file of D118, against the real backend (`margin --dev
// serve`) in a sandbox. There is no browser and no window, and nothing reaches the internet: a
// server in this script stands in for the provider of one calendar link.
//
//   bun run build && (cd src-tauri && cargo build)
//   scripts/e2e/make-fixtures.sh /tmp/margin-fixtures
//   node scripts/e2e/calendar-attack.mjs --simulate /tmp/margin-fixtures/call.wav \
//     --seed-models /tmp/margin-fixtures/models
import { spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const argv = process.argv.slice(2);
const opt = (k) => (argv.includes(k) ? path.resolve(argv[argv.indexOf(k) + 1]) : null);
const [simulate, seed] = [opt("--simulate"), opt("--seed-models")];
if (!simulate || !seed) throw new Error("usage: calendar-attack.mjs --simulate <call.wav> --seed-models <dir>");
const port = process.env.E2E_BRIDGE_PORT || "4685";
const bridge = `http://127.0.0.1:${port}`;

const base = fs.mkdtempSync(path.join(os.tmpdir(), "margin-calendar-attack-"));
const [home, margin] = [path.join(base, "home"), path.join(base, "margin")];
fs.mkdirSync(path.join(base, "bin"), { recursive: true });
fs.mkdirSync(home, { recursive: true });
fs.cpSync(seed, path.join(margin, "state/models"), { recursive: true, dereference: true });

const stamp = (ms) => new Date(ms).toISOString().replace(/[-:]|\.\d+/g, "");
const vevent = (uid, title, start, extra = "") => `BEGIN:VEVENT\r\nUID:${uid}\r\nSUMMARY:${title}\r\nDTSTART:${stamp(start)}\r\nDTEND:${stamp(start + 30 * 60000)}\r\n${extra}END:VEVENT\r\n`;
const two = "ATTENDEE;CN=Lena:mailto:lena@example.net\r\nATTENDEE;CN=Sam:mailto:sam@example.net\r\n";
let events = "";
const provider = http.createServer((_, res) => res.end(`BEGIN:VCALENDAR\r\nX-WR-CALNAME:Team\r\n${events}END:VCALENDAR\r\n`));
await new Promise((r) => provider.listen(0, "127.0.0.1", r));

// On Windows there is no calendar helper to stand in for, and the exe needs the DLLs beside it.
// So the script runs it where it is. A Windows program also needs the variables of the system.
const windows = process.platform === "win32";
const built = path.join(process.env.CARGO_TARGET_DIR || path.join(root, "src-tauri/target"), "debug", windows ? "margin.exe" : "margin");
const bin = windows ? built : path.join(base, "bin", "margin");
if (!windows) {
  fs.copyFileSync(built, bin);
  fs.chmodSync(bin, 0o755);
  fs.writeFileSync(path.join(base, "bin", "calendar-events"), "#!/bin/sh\nexit 2\n", { mode: 0o755 });
}
const windowsHome = windows ? { ...process.env, USERPROFILE: home, APPDATA: path.join(home, "AppData", "Roaming"), LOCALAPPDATA: path.join(home, "AppData", "Local") } : {};
const env = {
  ...windowsHome, HOME: home, MARGIN_HOME: margin, PATH: "/usr/bin:/bin", TMPDIR: process.env.TMPDIR ?? "/tmp", MARGIN_SIMULATE_CAPTURE: simulate, MARGIN_ROLLING_PIECE_SECS: "8",
  MARGIN_CALENDAR_FAKE: `127.0.0.1:${provider.address().port}`, MARGIN_CALENDAR_EVERY_MS: "500",
};

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(what, look, seconds = 60) {
  const end = Date.now() + seconds * 1000;
  while (Date.now() < end) {
    const v = await Promise.resolve().then(look).catch(() => null);
    if (v) return v;
    await sleep(200);
  }
  throw new Error(`timed out: ${what}`);
}
let app;
async function start() {
  app = spawn(bin, ["--dev", "serve", port], { env, stdio: "ignore" });
  await until("the bridge", () => fetch(`${bridge}/latest`).then((r) => r.ok));
}
async function stop() {
  const ended = new Promise((r) => app.once("exit", r));
  app.kill();
  await ended;
}
async function backend(cmd, args = {}) {
  const r = await (await fetch(`${bridge}/invoke`, { method: "POST", body: JSON.stringify({ cmd, args }) })).json();
  if (!r.ok) throw new Error(`${cmd}: ${r.error}`);
  return r.value;
}
/** Every offer since the start of this backend. */
const offers = async () => (await fetch(`${bridge}/events?since=0`).then((r) => r.json())).filter((e) => e.event === "calendar-upcoming").flatMap((e) => e.payload);

let [passed, failed] = [0, 0];
async function check(name, run) {
  try {
    await run();
    passed++;
    console.log(`ok    ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL  ${name}: ${String(e.message ?? e).slice(0, 500)}`);
  }
}
const assert = (ok, what) => { if (!ok) throw new Error(what); };

const now = Math.floor(Date.now() / 60000) * 60000;
const LINK = "https://calendar.example.com/private-SECRET0123456789/basic.ics";
const NASTY = "../../../x\\n---\\ninjected: true\\ncalendar_event: \"other\\\"  # {{7*7}} <img src=x onerror=alert(1)>";
try {
  await start();
  await backend("complete_onboarding");
  // An address like the second one is dropped, and an offer needs two people.
  events = vevent("one", NASTY, now, `ATTENDEE;CN="Lena^n- injected^': y":mailto:lena@example.net\r\nATTENDEE:mailto:"a:\\n b"@example.net\r\nATTENDEE;CN=Sam:mailto:sam@example.net\r\n`);
  await backend("set_calendar_on", { on: true });
  await backend("add_calendar_link", { link: LINK, name: "Team" });

  let first;
  await check("the offer has one line, with no control letter", async () => {
    first = await until("the offer", async () => (await offers())[0]);
    // eslint-disable-next-line no-control-regex
    assert(!/[\u0000-\u001f\u2028\u2029]/.test(first.title) && first.title.length <= 300, JSON.stringify(first));
    assert(!JSON.stringify(first).includes("lena"), "a person is in the offer");
  });
  await check("the title and the names stay data in the file, and the file stays in the meetings folder", async () => {
    await backend("start_calendar_notes", { offer: first });
    await sleep(6000);
    await backend("stop_recording", { notes: null, title: null });
    const meeting = await until("the meeting", async () => (await backend("list_meetings"))[0]);
    const text = fs.readFileSync(meeting.path, "utf8");
    const front = text.split("\n---")[0];
    assert(!/^injected/m.test(front) && !/^- injected/m.test(front), front);
    assert(/^calendar_event:/m.test(front) && (front.match(/^calendar_event:/gm) ?? []).length === 1, front);
    const dir = fs.realpathSync(path.join(home, "Documents", "Meetings"));
    assert(fs.realpathSync(meeting.path).startsWith(dir) && !path.basename(meeting.path).includes(".."), meeting.path);
    assert(!text.includes("SECRET"), "the link is in the file");
  });
  await check("one offer for each meeting, also after a restart", async () => {
    events += vevent("two", "Planning", Math.floor(Date.now() / 60000) * 60000, two);
    await backend("refresh_calendars");
    await until("the offer", async () => (await offers()).some((o) => o.title === "Planning"));
    await stop();
    await start();
    await sleep(3000);
    const again = (await offers()).filter((o) => o.title === "Planning").length;
    assert(again === 0, `Planning is offered again ${again} time after the restart`);
  });
  await check("a feed with 400 meetings at one time does not flood the person", async () => {
    // The link was only in memory, so the restart lost it.
    const at = Math.floor(Date.now() / 60000) * 60000;
    events = Array.from({ length: 400 }, (_, n) => vevent(`f${n}`, `Flood ${n}`, at, `${two}LOCATION:https://meet.google.com/aaa-bbbb-${String(n).padStart(3, "0")}\r\n`)).join("");
    await backend("add_calendar_link", { link: LINK.replace("0123", "9999"), name: "Flood" });
    await sleep(5000);
    const flood = (await offers()).filter((o) => o.title.startsWith("Flood"));
    const most = Math.max(0, ...Object.values(Object.groupBy(flood, (o) => o.title)).map((l) => l.length));
    assert(flood.length <= 10 && most <= 1, `${flood.length} offers and as many notifications in 5 s, and one meeting ${most} times`);
  });
} finally {
  app?.kill();
  provider.close();
  provider.closeAllConnections();
  if (process.env.E2E_KEEP) console.log(`kept ${base}`);
  else fs.rmSync(base, { recursive: true, force: true });
}
console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
