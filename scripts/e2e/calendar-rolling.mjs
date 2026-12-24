// Proof that core takes the rolling pieces when the calendar is on and answers differently each
// time (issue 29, DECISIONS.md D105).
//
// With the calendar on, core's final pass looks up the calendar event at the recording start
// and adds its title and attendees to the decode hints. A piece made with other hints is
// refused at Stop. Margin reads the calendar once, and the pieces and the job get the same
// event. This script shows that core then takes every piece, and that the proof can fail.
//
//   bun run build && (cd src-tauri && cargo build)
//   scripts/e2e/make-fixtures.sh /tmp/margin-fixtures
//   node scripts/e2e/calendar-rolling.mjs --audio /tmp/margin-fixtures/call.wav \
//     --seed-models /tmp/margin-fixtures/models [--speed 3] [--piece-secs 60] [--only fixed|control]
//
// It makes two sandboxes under $E2E_DIR/calendar-rolling (default /tmp/margin-e2e). Each one
// runs a copy of debug/margin with a fake calendar-events beside it. Core finds the helper
// beside the running binary first, so your real calendar is never read. The fake logs each
// call and answers with one event of six people that overlaps the recording. Each answer has
// the people in another order, as EventKit gives them. `pgrep` and `osascript` are fakes too,
// because core asks Calendar.app when a helper fails. The sandbox config has the calendar on,
// written by the binary and then edited, because the QA bridge refuses that switch.
//
// 1. "fixed": when Margin gives an event to the helper, the fake starts the helper that Margin
//    ships, which must print it. The script asserts that the calendar was read once, that core
//    took every piece and refused none, and that the meeting has the event title and its people.
// 2. "control": the fake ignores the event that Margin gives and answers from the calendar each
//    time. The pieces then have the names in another order than the job. Core must refuse them
//    with the reason that jobfacts.rs names `settings_or_hints`. So the check can fail.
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
if (!audio || !seed) throw new Error("usage: calendar-rolling.mjs --audio <call.wav> --seed-models <dir> [--speed 3] [--piece-secs 60] [--only fixed|control]");
if (process.platform !== "darwin") throw new Error("the calendar helper is macOS only");

const base = path.join(process.env.E2E_DIR || "/tmp/margin-e2e", "calendar-rolling");
const built = path.join(process.env.CARGO_TARGET_DIR || path.join(root, "src-tauri/target"), "debug");
const EVENT_TITLE = "Event title";
const PEOPLE = ["Maya Chen", "Daniel Okafor", "Sam Patel", "Lena Fischer", "Priya Raman", "Guest"];

// Core's text for a refused piece, and the name that jobfacts.rs keeps for it. A Rust test
// (jobfacts.rs) reads the pinned core source and fails when the text changes.
const REJECT_REASONS = [["different transcription settings or decode hints (title/context/calendar/vocabulary)", "settings_or_hints"]];

// The stand-in for calendar-events. It reads plan.json beside it.
// The sandbox-exec profile keeps the shipped helper away from every system service, so it can
// print the given event and can never read the real calendar.
const FAKE = `#!/usr/bin/python3 -I
import json, os, sys, time
here = os.path.dirname(os.path.abspath(__file__))
plan = json.load(open(os.path.join(here, "plan.json")))
args = sys.argv[1:]
with open(os.path.join(here, "calls.jsonl"), "a") as log:
    log.write(json.dumps({"t": time.time(), "args": args}) + "\\n")
if args[:1] == ["--status"]:
    print(json.dumps({"calendar_access": "full-access"}))
    sys.exit(0)
given = os.path.join(os.environ["MINUTES_HOME"], "calendar-replay", (args + [""] * 3)[2] + ".jsonl")
if plan["replay"] and os.path.exists(given):
    os.execv("/usr/bin/sandbox-exec", ["sandbox-exec", "-p", "(version 1)(allow default)(deny mach-lookup)", plan["shipped"], *args])
counter = os.path.join(here, "count")
n = int(open(counter).read()) if os.path.exists(counter) else 0
open(counter, "w").write(str(n + 1))
people = plan["people"]
turn = n % len(people)
# lookahead, lookback, and the reference time when core sends one (else now)
ref = int(args[2]) if len(args) > 2 else int(time.time())
start, end = ref - 300, ref + 3600
fmt = lambda t: time.strftime("%Y-%m-%d %H:%M", time.localtime(t))
print(json.dumps({
    "title": plan["title"],
    "start": fmt(start),
    "minutes_until": round((start - ref) / 60),
    "attendees": people[turn:] + people[:turn],
    "url": "https://meet.example.com/abc",
    "calendar": "Calendar",
    "end": fmt(end),
    "uid": "event-uid-1",
}))
`;

const assert = (cond, msg) => {
  if (!cond) throw new Error(msg);
};

/** Sets key = value in [section] of a TOML text. The section and the key may be missing. */
function setKey(toml, section, key, value) {
  const lines = toml.split("\n");
  const at = lines.indexOf(`[${section}]`);
  if (at < 0) return `${toml.replace(/\n*$/, "\n")}\n[${section}]\n${key} = ${value}\n`;
  let end = at + 1;
  while (end < lines.length && !lines[end].startsWith("[")) end++;
  const own = lines.slice(at + 1, end).findIndex((l) => l.startsWith(`${key} =`));
  if (own >= 0) lines[at + 1 + own] = `${key} = ${value}`;
  else lines.splice(at + 1, 0, `${key} = ${value}`);
  return lines.join("\n");
}

function scenario(name, replay) {
  const dir = path.join(base, name);
  fs.rmSync(dir, { recursive: true, force: true });
  const [home, marginHome, bin] = ["home", "margin", "bin"].map((d) => path.join(dir, d));
  for (const d of [home, bin]) fs.mkdirSync(d, { recursive: true });
  fs.cpSync(seed, path.join(marginHome, "state/models"), { recursive: true });
  for (const f of ["margin", "margin-speech"]) if (fs.existsSync(path.join(built, f))) fs.copyFileSync(path.join(built, f), path.join(bin, f));
  fs.writeFileSync(path.join(bin, "calendar-events"), FAKE);
  for (const f of ["pgrep", "osascript"]) fs.writeFileSync(path.join(bin, f), "#!/bin/sh\nexit 1\n");
  const shipped = path.join(built, "calendar-events");
  fs.writeFileSync(path.join(bin, "plan.json"), JSON.stringify({ title: EVENT_TITLE, people: PEOPLE, replay, shipped }));
  for (const f of ["margin", "margin-speech", "calendar-events", "pgrep", "osascript"]) if (fs.existsSync(path.join(bin, f))) fs.chmodSync(path.join(bin, f), 0o755);
  const env = { ...process.env, HOME: home, MARGIN_HOME: marginHome, MARGIN_ROLLING_PIECE_SECS: pieceSecs, PATH: `${bin}:/usr/bin:/bin` };
  const margin = (...a) => spawnSync(path.join(bin, "margin"), ["--dev", ...a], { env, encoding: "utf8", maxBuffer: 64 << 20 });

  // The binary writes a fresh config on its first command. Then the calendar goes on.
  const listed = margin("list");
  assert(listed.status === 0, `margin --dev list: ${listed.stderr}`);
  const cfgPath = path.join(marginHome, "config.toml");
  let cfg = fs.readFileSync(cfgPath, "utf8");
  for (const [key, value] of [["enabled", "true"], ["use_event_title_for_meeting_title", "true"], ["require_attendees_or_url", "true"]]) cfg = setKey(cfg, "calendar", key, value);
  fs.writeFileSync(cfgPath, cfg);
  const calendar = cfg.match(/^\[calendar\]\n(?:[^\[].*\n)*/m)?.[0] ?? "";
  assert(/^enabled = true$/m.test(calendar) && /^use_event_title_for_meeting_title = true$/m.test(calendar) && /^require_attendees_or_url = true$/m.test(calendar), `calendar section: ${calendar}`);

  const run = margin("rolling-job", path.resolve(audio), String(speed), "--untitled");
  assert(run.status === 0, `rolling-job failed: ${run.stderr.split("\n").slice(-5).join(" | ")}`);
  const result = JSON.parse(run.stdout.trim().split("\n").at(-1));

  const calls = fs.existsSync(path.join(bin, "calls.jsonl")) ? fs.readFileSync(path.join(bin, "calls.jsonl"), "utf8").trim().split("\n").filter(Boolean).map((l) => JSON.parse(l)) : [];
  const lookups = calls.filter((c) => c.args[0] !== "--status");
  const reads = Number(fs.readFileSync(path.join(bin, "count"), "utf8"));
  const log = fs.readFileSync(path.join(marginHome, "state/logs/margin.log"), "utf8");
  const offered = [...log.matchAll(/checkpoint spans (?:source=\w+ )?offered=(\d+) accepted=(\d+)/g)].map((m) => [+m[1], +m[2]]);
  const reasons = [...log.matchAll(/ignoring checkpoint span; that range is transcribed again.*?reason="?([^"\n]*?)"?(?:\s+\w+=|\n|$)/g)].map((m) => m[1]);
  const named = reasons.map((r) => REJECT_REASONS.find(([text]) => r.includes(text))?.[1] ?? `other (${r})`);
  const meeting = result.output && fs.existsSync(result.output) ? fs.readFileSync(result.output, "utf8") : "";
  const title = (meeting.match(/^title: ["']?(.*?)["']?$/m) || [])[1];
  return { result, lookups, reads, meeting, taken: offered.reduce((n, [, a]) => n + a, 0), offered: offered.reduce((n, [o]) => n + o, 0), named, title };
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
  console.log(`     the helper ran ${s.lookups.length} times and read the calendar ${s.reads} times`);
  console.log(`     pieces offered ${s.offered}, taken ${s.taken}, refused ${s.named.length}${s.named.length ? ` (${[...new Set(s.named)].join(", ")})` : ""}, spans in the checkpoint ${s.result.spans}`);
  console.log(`     after Stop: transcript ready in ${s.result.after_stop_transcript_ready_secs?.toFixed(1)} s, complete in ${s.result.after_stop_complete_secs.toFixed(1)} s, for ${s.result.audio_secs.toFixed(0)} s of audio`);
  console.log(`     meeting title: ${s.title}`);
};

const only = opt("--only");
console.log(`speed ${speed}, pieces of ${pieceSecs} s`);
if (only !== "control") {
  const fixed = scenario("fixed", true);
  console.log("fixed: the calendar gives the six people in another order each time");
  summary(fixed);
  check("fixed: the calendar was read once", () => assert(fixed.reads === 1, `the calendar was read ${fixed.reads} times`));
  check("fixed: core took every piece and refused none", () => {
    assert(fixed.offered >= 1, `no piece was offered (spans ${fixed.result.spans})`);
    assert(fixed.taken === fixed.offered && fixed.named.length === 0, `offered ${fixed.offered}, taken ${fixed.taken}, refused ${fixed.named.join(", ")}`);
    assert(fixed.result.error == null && fixed.result.output, `job: ${fixed.result.state} ${fixed.result.error}`);
  });
  check("fixed: the meeting has the event title and its people", () => {
    assert(fixed.title === EVENT_TITLE, `title: ${fixed.title}`);
    for (const name of PEOPLE) assert(fixed.meeting.includes(name), `${name} is not in the meeting`);
  });
}

if (only !== "fixed") {
  const control = scenario("control", false);
  console.log("control: the same calendar, and the helper ignores the event that Margin gives");
  summary(control);
  check("control: core refuses the pieces as settings_or_hints", () => {
    assert(control.offered >= 1, `no piece was offered (spans ${control.result.spans})`);
    assert(control.taken < control.offered, `core took ${control.taken} of ${control.offered} pieces`);
    assert(control.named.length >= 1 && control.named.every((n) => n === "settings_or_hints"), `reasons: ${control.named.join(", ") || "none"}`);
  });
}

if (!argv.includes("--keep")) fs.rmSync(base, { recursive: true, force: true });
const failed = results.filter((r) => !r.ok);
console.log(`\n${results.length - failed.length}/${results.length} passed.`);
process.exit(failed.length ? 1 : 0);
