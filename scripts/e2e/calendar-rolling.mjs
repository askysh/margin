// Proof that core takes the rolling pieces when Margin has a calendar (issue 29, DECISIONS.md
// D105 and D118).
//
// Core's final pass adds the title and the people of the calendar event to the decode hints. A
// piece that was made with other hints is refused at Stop, and the whole call is transcribed
// again. Margin reads its calendars once, gives the event to the job, and makes the hints of the
// pieces itself with a copy of core's rule. This script shows with a real job that core then
// takes every piece.
//
//   bun run build && (cd src-tauri && cargo build)
//   scripts/e2e/make-fixtures.sh /tmp/margin-fixtures
//   node scripts/e2e/calendar-rolling.mjs --audio /tmp/margin-fixtures/call.wav \
//     --seed-models /tmp/margin-fixtures/models [--speed 3] [--piece-secs 60] [--only mac|link|hand]
//
// It makes three sandboxes under $E2E_DIR/calendar-rolling (default /tmp/margin-e2e). Each one runs
// a copy of debug/margin with a fake calendar-events beside it, so your real calendar is never
// read. `pgrep` and `osascript` are fakes too, because core asks Calendar.app when a helper fails.
//
// 1. "mac": the calendars of the Mac. The fake helper answers with one event of six people, in
//    another order at each question. Margin must ask once.
// 2. "link": a calendar link, whose events are on the disk. The helper must not run at all. This
//    is also the way of Windows, which has no helper. On Windows the script leaves out part 1.
// 3. "hand": the same link, and a start by hand. Core must get an event with no title and no
//    people, take every piece, and look for no event itself. Nothing of the event is in the
//    meeting. The first two are a click on Margin's message (`rolling-job --offer`).
//
// The first two assert that core took every piece and refused none, and that the meeting has the title and
// the people of the event. `the_hints_are_those_of_core_for_every_kind_of_name_and_title` in
// calendar_lookup_tests.rs compares the copy of the rule with core for many names.
//
// The recording is untitled (`rolling-job --untitled`), as one that the person never named.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const argv = process.argv.slice(2);
const opt = (k, d) => (argv.includes(k) ? argv[argv.indexOf(k) + 1] : d);
const audio = opt("--audio");
const seed = opt("--seed-models");
const speed = Number(opt("--speed", "3"));
const pieceSecs = opt("--piece-secs", "60");
if (!audio || !seed) throw new Error("usage: calendar-rolling.mjs --audio <call.wav> --seed-models <dir> [--speed 3] [--piece-secs 60] [--only mac|link|hand]");
const windows = process.platform === "win32";
if (!windows && process.platform !== "darwin") throw new Error("this pass is for macOS and Windows");
if (windows && opt("--only") === "mac") throw new Error("the calendar helper is macOS only");

const base = path.join(process.env.E2E_DIR || "/tmp/margin-e2e", "calendar-rolling");
const built = path.join(process.env.CARGO_TARGET_DIR || path.join(root, "src-tauri/target"), "debug");
const EVENT_TITLE = "Event title";
const PEOPLE = ["Maya Chen", "Daniel Okafor", "Sam Patel", "Lena Fischer", "Priya Raman", "Guest"];

// Core's text for a refused piece, and the name that jobfacts.rs keeps for it. A Rust test
// (jobfacts.rs) reads the pinned core source and fails when the text changes.
const REJECT_REASONS = [["different transcription settings or decode hints (title/context/calendar/vocabulary)", "settings_or_hints"]];

// The stand-in for calendar-events. It reads plan.json beside it, and answers Margin's question
// for the events between two times. Any other question is one of core's, and it gets nothing.
const FAKE = `#!/usr/bin/python3 -I
import json, os, sys, time
here = os.path.dirname(os.path.abspath(__file__))
plan = json.load(open(os.path.join(here, "plan.json")))
args = sys.argv[1:]
with open(os.path.join(here, "calls.jsonl"), "a") as log:
    log.write(json.dumps({"t": time.time(), "args": args}) + "\\n")
if args[:2] != ["--margin", "events"]:
    sys.exit(0)
counter = os.path.join(here, "count")
n = int(open(counter).read()) if os.path.exists(counter) else 0
open(counter, "w").write(str(n + 1))
turn = n % len(plan["people"])
people = plan["people"][turn:] + plan["people"][:turn]
print(json.dumps({
    "uid": "event-uid-1", "title": plan["title"], "start": plan["start"], "end": plan["start"] + 3600, "calendar": "c1", "free": False,
    "place": "https://zoom.us/j/123456", "people": [{"name": p, "email": ""} for p in people],
}))
`;

const assert = (cond, msg) => {
  if (!cond) throw new Error(msg);
};

function scenario(name, byHand) {
  const dir = path.join(base, name);
  fs.rmSync(dir, { recursive: true, force: true });
  const [home, marginHome, bin] = ["home", "margin", "bin"].map((d) => path.join(dir, d));
  for (const d of [home, bin, path.join(marginHome, "state/calendars")]) fs.mkdirSync(d, { recursive: true });
  fs.cpSync(seed, path.join(marginHome, "state/models"), { recursive: true, dereference: true });
  // Windows finds the DLLs of the exe beside it.
  const programs = windows ? ["margin.exe", ...fs.readdirSync(built).filter((f) => f.endsWith(".dll"))] : ["margin", "margin-speech"];
  for (const f of programs) if (fs.existsSync(path.join(built, f))) fs.copyFileSync(path.join(built, f), path.join(bin, f));
  const start = Math.floor(Date.now() / 1000) - 300;
  fs.writeFileSync(path.join(bin, "calendar-events"), FAKE);
  for (const f of ["pgrep", "osascript"]) fs.writeFileSync(path.join(bin, f), "#!/bin/sh\nexit 1\n");
  fs.writeFileSync(path.join(bin, "plan.json"), JSON.stringify({ title: EVENT_TITLE, people: PEOPLE, start }));
  for (const f of ["margin", "margin-speech", "calendar-events", "pgrep", "osascript"]) if (fs.existsSync(path.join(bin, f))) fs.chmodSync(path.join(bin, f), 0o755);
  const windowsHome = windows ? { USERPROFILE: home, APPDATA: path.join(home, "AppData", "Roaming"), LOCALAPPDATA: path.join(home, "AppData", "Local") } : {};
  const env = { ...process.env, HOME: home, ...windowsHome, MARGIN_HOME: marginHome, MARGIN_ROLLING_PIECE_SECS: pieceSecs, PATH: [bin, "/usr/bin", "/bin"].join(path.delimiter) };
  const margin = (...a) => spawnSync(path.join(bin, windows ? "margin.exe" : "margin"), ["--dev", ...a], { env, encoding: "utf8", maxBuffer: 64 << 20 });

  const source = name === "mac"
    ? { id: "system", kind: "system", provider: "macOS", label: "Calendars on this Mac", on: true, calendars: [] }
    : { id: "c1", kind: "link", provider: "Google", label: "Work", on: true, calendars: [{ id: "0", name: "Work", on: true, folder: "invites" }] };
  fs.writeFileSync(path.join(marginHome, "calendars.json"), JSON.stringify({ on: true, sources: [source] }));
  if (name !== "mac") {
    const event = { uid: "event-uid-1", title: EVENT_TITLE, start, end: start + 3600, online: true, people: PEOPLE.map((p) => ({ name: p, email: "" })), calendars: [{ source: "c1", calendar: "0" }] };
    fs.writeFileSync(path.join(marginHome, "state/calendars/c1.json"), JSON.stringify({ updated: start + 300, complete: true, first_day: Math.floor(start / 86400) * 86400 - 86400, events: [event] }));
  }
  // The binary writes a fresh config on its first command. The app sets this key at its start.
  const listed = margin("list");
  assert(listed.status === 0, `margin --dev list: ${listed.stderr}`);
  const cfgPath = path.join(marginHome, "config.toml");
  const cfg = fs.readFileSync(cfgPath, "utf8").replace("use_event_title_for_meeting_title = false", "use_event_title_for_meeting_title = true");
  const calendar = cfg.match(/^\[calendar\]\n(?:[^\[].*\n)*/m)?.[0] ?? "";
  assert(/^enabled = false$/m.test(calendar) && /^use_event_title_for_meeting_title = true$/m.test(calendar), `calendar section: ${calendar}`);
  fs.writeFileSync(cfgPath, cfg);

  const run = margin("rolling-job", path.resolve(audio), String(speed), "--untitled", ...(byHand ? [] : ["--offer"]));
  assert(run.status === 0, `rolling-job failed: ${run.stderr.split("\n").slice(-5).join(" | ")}`);
  const result = JSON.parse(run.stdout.trim().split("\n").at(-1));

  const calls = fs.existsSync(path.join(bin, "calls.jsonl")) ? fs.readFileSync(path.join(bin, "calls.jsonl"), "utf8").trim().split("\n").filter(Boolean).map((l) => JSON.parse(l)) : [];
  const reads = calls.filter((c) => c.args[0] === "--margin").length;
  const log = fs.readFileSync(path.join(marginHome, "state/logs/margin.log"), "utf8");
  const offered = [...log.matchAll(/checkpoint spans (?:source=\w+ )?offered=(\d+) accepted=(\d+)/g)].map((m) => [+m[1], +m[2]]);
  const reasons = [...log.matchAll(/ignoring checkpoint span; that range is transcribed again.*?reason="?([^"\n]*?)"?(?:\s+\w+=|\n|$)/g)].map((m) => m[1]);
  const named = reasons.map((r) => REJECT_REASONS.find(([text]) => r.includes(text))?.[1] ?? `other (${r})`);
  const meeting = result.output && fs.existsSync(result.output) ? fs.readFileSync(result.output, "utf8") : "";
  const title = (meeting.match(/^title: ["']?(.*?)["']?$/m) || [])[1];
  return { result, calls: calls.length, reads, meeting, taken: offered.reduce((n, [, a]) => n + a, 0), offered: offered.reduce((n, [o]) => n + o, 0), named, title };
}

const results = [];
const check = (name, fn) => {
  try {
    fn();
    results.push({ name, ok: true });
    console.log(`ok   ${name}`);
  } catch (e) {
    results.push({ name, ok: false });
    console.log(`FAIL ${name}: ${e.message}`);
  }
};

const summary = (s) => {
  console.log(`     the helper ran ${s.calls} times, ${s.reads} of them for Margin`);
  console.log(`     pieces offered ${s.offered}, taken ${s.taken}, refused ${s.named.length}${s.named.length ? ` (${[...new Set(s.named)].join(", ")})` : ""}, spans in the checkpoint ${s.result.spans}`);
  console.log(`     after Stop: transcript ready in ${s.result.after_stop_transcript_ready_secs?.toFixed(1)} s, complete in ${s.result.after_stop_complete_secs.toFixed(1)} s, for ${s.result.audio_secs.toFixed(0)} s of audio`);
  console.log(`     meeting title: ${s.title}`);
};

const only = opt("--only");
console.log(`speed ${speed}, pieces of ${pieceSecs} s`);
for (const [name, reads] of [["mac", 1], ["link", 0], ["hand", 0]]) {
  if ((only && only !== name) || (windows && name === "mac")) continue;
  const run = scenario(name, name === "hand");
  console.log(`${name}:`);
  summary(run);
  check(`${name}: the calendar of the Mac was read ${reads} times, and core asked for nothing`, () => assert(run.reads === reads && run.calls === reads, `read ${run.reads} times, ${run.calls} calls`));
  check(`${name}: core took every piece and refused none`, () => {
    assert(run.offered >= 1, `no piece was offered (spans ${run.result.spans})`);
    assert(run.taken === run.offered && run.named.length === 0, `offered ${run.offered}, taken ${run.taken}, refused ${run.named.join(", ")}`);
    assert(run.result.error == null && run.result.output, `job: ${run.result.state} ${run.result.error}`);
  });
  if (name === "hand") {
    check("hand: nothing of the event is in the meeting", () => {
      for (const word of [EVENT_TITLE, "Maya Chen", "Daniel Okafor", "Lena Fischer"]) assert(run.meeting && !run.meeting.includes(word), `${word} is in the meeting`);
    });
    continue;
  }
  check(`${name}: the meeting has the event title and its people`, () => {
    assert(run.title === EVENT_TITLE, `title: ${run.title}`);
    for (const person of PEOPLE) assert(run.meeting.includes(person), `${person} is not in the meeting`);
  });
}

if (!argv.includes("--keep")) fs.rmSync(base, { recursive: true, force: true });
const failed = results.filter((r) => !r.ok);
console.log(`\n${results.length - failed.length}/${results.length} passed.`);
process.exit(failed.length ? 1 : 0);
