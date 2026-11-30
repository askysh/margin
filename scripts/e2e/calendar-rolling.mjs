// Proof that core takes the rolling pieces when the calendar is on (issue 29, DECISIONS.md D96).
//
// With the calendar on, core's final pass looks up the calendar event at the recording start
// and adds its title and attendees to the decode hints. A piece made with other hints is
// refused at Stop. Margin's rolling thread makes its hints with the same lookup and the same
// start time. This script shows that the two lookups agree, and that the proof can fail.
//
//   bun run build && (cd src-tauri && cargo build)
//   scripts/e2e/make-fixtures.sh /tmp/margin-fixtures
//   node scripts/e2e/calendar-rolling.mjs --audio /tmp/margin-fixtures/call.wav \
//     --seed-models /tmp/margin-fixtures/models [--speed 0.8] [--piece-secs 60]
//
// It makes two sandboxes under $E2E_DIR/calendar-rolling (default /tmp/margin-e2e). Each one
// runs a copy of debug/margin with a fake calendar-events beside it. Core finds the helper
// beside the running binary first, so your real calendar is never read. The fake logs each
// call (its arguments and the time) and answers with one event that overlaps the recording.
// The event is a generic one. The sandbox config has the calendar on, written by the binary
// and then edited, because the QA bridge refuses that switch.
//
// 1. "steady": the fake gives the same answer every time. The script asserts that the helper
//    ran at least twice with the same reference time, that core took every piece and refused
//    none, and that the meeting has the event title.
// 2. "control": the fake gives another title from the second call on. Core must refuse the
//    pieces with the reason that jobfacts.rs names `settings_or_hints`.
//
// The recording is untitled (`rolling-job --untitled`), as one that the person never named.
// For core to look up the event with the same reference time at the first piece and at the
// final pass, the first piece must start more than 60 s of wall time after the start
// (`events_overlapping`: within 60 s of now, core asks for "now" and sends no time). The
// script checks that, from the arguments that the fake logged. Pieces are long and the speed
// is low, so the first piece starts after about 80 s. A piece is due a little after its length.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const argv = process.argv.slice(2);
const opt = (k, d) => (argv.includes(k) ? argv[argv.indexOf(k) + 1] : d);
const audio = opt("--audio");
const seed = opt("--seed-models");
const speed = Number(opt("--speed", "0.8"));
const pieceSecs = opt("--piece-secs", "60");
if (!audio || !seed) throw new Error("usage: calendar-rolling.mjs --audio <call.wav> --seed-models <dir> [--speed 0.8] [--piece-secs 60]");
if (process.platform !== "darwin") throw new Error("the calendar helper is macOS only");

const base = path.join(process.env.E2E_DIR || "/tmp/margin-e2e", "calendar-rolling");
const built = path.join(process.env.CARGO_TARGET_DIR || path.join(root, "src-tauri/target"), "debug");
const EVENT_TITLE = "Event title";
const OTHER_TITLE = "Other event title";

// Core's text for a refused piece, and the name that jobfacts.rs keeps for it. A Rust test
// (jobfacts.rs) reads the pinned core source and fails when the text changes.
const REJECT_REASONS = [["different transcription settings or decode hints (title/context/calendar/vocabulary)", "settings_or_hints"]];

// The stand-in for calendar-events. It reads plan.json beside it.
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
counter = os.path.join(here, "count")
n = int(open(counter).read()) if os.path.exists(counter) else 0
open(counter, "w").write(str(n + 1))
# lookahead, lookback, and the reference time when core sends one (else now)
ref = int(args[2]) if len(args) > 2 else int(time.time())
start, end = ref - 300, ref + 3600
fmt = lambda t: time.strftime("%Y-%m-%d %H:%M", time.localtime(t))
print(json.dumps({
    "title": plan["title"] if n < plan["first_calls"] else plan["later_title"],
    "start": fmt(start),
    "minutes_until": round((start - ref) / 60),
    "attendees": ["attendee-one@example.com", "attendee-two@example.com"],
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

function scenario(name, plan) {
  const dir = path.join(base, name);
  fs.rmSync(dir, { recursive: true, force: true });
  const [home, marginHome, bin] = ["home", "margin", "bin"].map((d) => path.join(dir, d));
  for (const d of [home, bin]) fs.mkdirSync(d, { recursive: true });
  fs.cpSync(seed, path.join(marginHome, "state/models"), { recursive: true });
  for (const f of ["margin", "margin-speech"]) if (fs.existsSync(path.join(built, f))) fs.copyFileSync(path.join(built, f), path.join(bin, f));
  fs.writeFileSync(path.join(bin, "calendar-events"), FAKE);
  fs.writeFileSync(path.join(bin, "plan.json"), JSON.stringify(plan));
  for (const f of ["margin", "margin-speech", "calendar-events"]) if (fs.existsSync(path.join(bin, f))) fs.chmodSync(path.join(bin, f), 0o755);
  const env = { ...process.env, HOME: home, MARGIN_HOME: marginHome, MARGIN_ROLLING_PIECE_SECS: pieceSecs };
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

  const began = Date.now() / 1000;
  const run = margin("rolling-job", path.resolve(audio), String(speed), "--untitled");
  const ended = Date.now() / 1000;
  assert(run.status === 0, `rolling-job failed: ${run.stderr.split("\n").slice(-5).join(" | ")}`);
  const result = JSON.parse(run.stdout.trim().split("\n").at(-1));

  const calls = fs.existsSync(path.join(bin, "calls.jsonl")) ? fs.readFileSync(path.join(bin, "calls.jsonl"), "utf8").trim().split("\n").filter(Boolean).map((l) => JSON.parse(l)) : [];
  const lookups = calls.filter((c) => c.args[0] !== "--status");
  const log = fs.readFileSync(path.join(marginHome, "state/logs/margin.log"), "utf8");
  const offered = [...log.matchAll(/checkpoint spans (?:source=\w+ )?offered=(\d+) accepted=(\d+)/g)].map((m) => [+m[1], +m[2]]);
  const reasons = [...log.matchAll(/ignoring checkpoint span; that range is transcribed again.*?reason="?([^"\n]*?)"?(?:\s+\w+=|\n|$)/g)].map((m) => m[1]);
  const named = reasons.map((r) => REJECT_REASONS.find(([text]) => r.includes(text))?.[1] ?? `other (${r})`);
  const title = result.output && fs.existsSync(result.output) ? (fs.readFileSync(result.output, "utf8").match(/^title: ["']?(.*?)["']?$/m) || [])[1] : null;
  return { dir, run, result, calls, lookups, began, ended, taken: offered.reduce((n, [, a]) => n + a, 0), offered: offered.reduce((n, [o]) => n + o, 0), named, title };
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
  const epochs = s.lookups.map((c) => c.args[2] ?? "none");
  console.log(`     ${s.lookups.length} lookups, reference times: ${epochs.join(", ")}`);
  console.log(`     first lookup ${(s.lookups[0]?.t - s.began).toFixed(0)} s after the run began (the run took ${(s.ended - s.began).toFixed(0)} s)`);
  console.log(`     pieces offered ${s.offered}, taken ${s.taken}, refused ${s.named.length}${s.named.length ? ` (${[...new Set(s.named)].join(", ")})` : ""}, spans in the checkpoint ${s.result.spans}`);
  console.log(`     meeting title: ${s.title}`);
};

console.log(`speed ${speed}, pieces of ${pieceSecs} s`);
const steady = scenario("steady", { title: EVENT_TITLE, later_title: EVENT_TITLE, first_calls: 99 });
console.log("steady: the fake answers the same every time");
summary(steady);
check("steady: the helper ran at least twice, both times with the same reference time", () => {
  assert(steady.lookups.length >= 2, `${steady.lookups.length} lookups`);
  const first = steady.lookups[0].args;
  assert(first.length === 3 && /^\d+$/.test(first[2]), `the first lookup sent no reference time: ${first.join(" ")}. The first piece started within 60 s of Start. Use a lower --speed or a longer --piece-secs.`);
  const epochs = new Set(steady.lookups.map((c) => c.args[2]));
  assert(epochs.size === 1, `reference times differ: ${[...epochs].join(", ")}`);
});
check("steady: core took every piece and refused none", () => {
  assert(steady.offered >= 1, `no piece was offered (spans ${steady.result.spans})`);
  assert(steady.taken === steady.offered && steady.named.length === 0, `offered ${steady.offered}, taken ${steady.taken}, refused ${steady.named.join(", ")}`);
  assert(steady.result.error == null && steady.result.output, `job: ${steady.result.state} ${steady.result.error}`);
});
check("steady: the meeting has the event title", () => {
  assert(steady.title === EVENT_TITLE, `title: ${steady.title}`);
});

const control = scenario("control", { title: EVENT_TITLE, later_title: OTHER_TITLE, first_calls: 1 });
console.log("control: the fake gives another title from the second call");
summary(control);
check("control: core refuses the pieces as settings_or_hints", () => {
  assert(control.lookups.length >= 2, `${control.lookups.length} lookups`);
  assert(control.offered >= 1, `no piece was offered (spans ${control.result.spans})`);
  assert(control.taken < control.offered, `core took ${control.taken} of ${control.offered} pieces`);
  assert(control.named.length >= 1 && control.named.every((n) => n === "settings_or_hints"), `reasons: ${control.named.join(", ") || "none"}`);
});

if (!argv.includes("--keep")) fs.rmSync(base, { recursive: true, force: true });
const failed = results.filter((r) => !r.ok);
console.log(`\n${results.length - failed.length}/${results.length} passed.`);
process.exit(failed.length ? 1 : 0);
