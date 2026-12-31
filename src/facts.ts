// The sentences that the app writes from the facts of a job (jobfacts.rs) and from the
// progress of rolling transcription (rolling.rs). Each function returns null or an empty
// list when there is nothing to say, so a quiet app stays quiet. They are pure, so
// `bun test` covers them.
import type { AttemptFacts, JobFacts, MachineFacts, RollingProgress, SourceSecs } from "./api";
import { span } from "./times";
import { APP_NAME } from "./platform";
import { SLOW, slowText } from "./models";

/** Rolling transcription is "behind" when more than this much of the meeting waits. */
export const BEHIND_SECS = 4 * 60;
/** The audio left at Stop is worth a line when it is more than this. */
export const LEFT_SECS = 5 * 60;
/** Time asleep is worth a line when it is more than this. */
export const ASLEEP_SECS = 60;

/** "1 minute", "23 minutes". Whole minutes, never fewer than one. */
export function minutes(secs: number): string {
  const n = Math.max(1, Math.round(secs / 60));
  return `${n} ${n === 1 ? "minute" : "minutes"}`;
}

/** The longer side of a call, or the one recording of a meeting in person. Null when
 * the facts do not say. */
export function mainSecs(kind: JobFacts["kind"], s: SourceSecs): number | null {
  if (kind === "call") {
    const both = [s.voice, s.system].filter((v): v is number => v != null);
    if (both.length) return Math.max(...both);
  }
  return s.recording;
}

// --- During the meeting (the live view and the chip) ---

/** The line in the live view, or null when transcribing during the meeting is fine. */
export function rollingNotice(p: RollingProgress | null | undefined): string | null {
  if (!p) return null;
  if (p.stopped) return `Transcribing during the meeting stopped. ${APP_NAME} transcribes the rest after Stop.`;
  if (p.waiting) return `${APP_NAME} is still transcribing your last meeting. It catches up on this one after that.`;
  if (p.behind_secs > BEHIND_SECS) {
    return `${minutes(p.behind_secs)} of the meeting are not transcribed yet. ${APP_NAME} does them after Stop.`;
  }
  return null;
}

/** The chip has no room for a sentence. It shows this in its tooltip. */
export function rollingChipHint(p: RollingProgress | null | undefined): string | null {
  if (!p) return null;
  if (p.stopped) return `Transcribing during the meeting stopped. ${APP_NAME} does the rest after Stop.`;
  if (p.waiting) return `${APP_NAME} catches up after your last meeting is transcribed.`;
  if (p.behind_secs > BEHIND_SECS) return `${minutes(p.behind_secs)} are not transcribed yet. ${APP_NAME} does them after Stop.`;
  return null;
}

/** Said while Stop waits for the piece that rolling transcription is on (D114). */
export const FINISHING = "Finishing the last minutes";

/** The short words on the chip when the audio has a problem. */
export const CHIP_ALERT = "Audio problem";

// --- While the job works (the processing view) ---

/** The line that is always there while a job works. */
export function awakeLine(device: string): string {
  return device === "Mac"
    ? `${APP_NAME} keeps your Mac awake until this is done. Closing the lid pauses it.`
    : `${APP_NAME} keeps your ${device} awake until this is done. Putting it to sleep pauses it.`;
}

/** The audio that is left on both sides of a call, or in the one recording. */
function allLeft(f: JobFacts): number | null {
  const { recording, voice, system } = f.audio_left_at_stop;
  if (f.kind === "call" && (voice != null || system != null)) return (voice ?? 0) + (system ?? 0);
  return recording;
}

/** "about 2 hours", "about 40 minutes". */
function aboutTime(secs: number): string {
  if (secs < 90 * 60) return `about ${minutes(secs)}`;
  const hours = Math.round(secs / 3600);
  return `about ${hours} ${hours === 1 ? "hour" : "hours"}`;
}

/** Lines that say why a job takes long. Empty when the facts have nothing to say. The app
 * gives a time only for a computer that is too slow for its model (D152): "at most", because
 * the silence in the audio needs no compute. The speed changes with heat, and speakers are
 * separated after the words. */
export function waitLines(f: JobFacts | null | undefined, device = "Mac"): string[] {
  if (!f) return [];
  const lines: string[] = [];
  const left = mainSecs(f.kind, f.audio_left_at_stop);
  if (left != null && left > LEFT_SECS) {
    lines.push(`About ${minutes(left)} of audio were left to transcribe at Stop.`);
    if (!f.rolling.on) lines.push(`Transcribe during the meeting was off, so ${APP_NAME} transcribed it all after Stop.`);
    else if (f.rolling.stopped) lines.push("Transcribing during the meeting stopped before the end.");
    else if (f.rolling.behind_secs > BEHIND_SECS) lines.push(`${APP_NAME} could not keep up while you recorded.`);
    const slow = slowText(f.model, f.compute_per_sec, device);
    const all = allLeft(f);
    if (slow && all != null) lines.push(`${slow} The words that are left can take up to ${aboutTime(all * (f.compute_per_sec ?? SLOW))}.`);
  }
  if (f.attempts.length > 1 && f.attempts[f.attempts.length - 2].error_kind === "transcribe.stalled") {
    lines.push(`The try before this one made no progress, so ${APP_NAME} stopped it and started again.`);
  }
  if (f.asleep_secs != null && f.asleep_secs > ASLEEP_SECS) {
    lines.push(`The ${device} was asleep for ${minutes(f.asleep_secs)} of this.`);
  }
  return lines;
}

// --- A finished meeting (Details) ---

export interface FactRow {
  label: string;
  /** One or more lines. */
  lines: string[];
}

const POWER: Record<string, string> = { ac: "plugged in", battery: "on battery", ups: "on a UPS" };
const HEAT: Record<string, string> = { nominal: "normal", fair: "fair", serious: "serious", critical: "critical" };
const STATE: Record<string, string> = {
  queued: "Queued",
  transcribing: "Transcribing",
  "transcript-only": "Transcribing",
  diarizing: "Telling speakers apart",
  summarizing: "Summarizing",
  saving: "Saving",
};

/** "Voice 40m, call 41m", or "Recording 30m". Sources with no figure are left out. */
export function audioText(kind: JobFacts["kind"], s: SourceSecs): string | null {
  const parts: string[] = [];
  const add = (label: string, v: number | null) => v != null && parts.push(`${label} ${span(v * 1000)}`);
  if (kind === "call") {
    add("Microphone", s.voice);
    add("Call audio", s.system);
    if (!parts.length) add("Recording", s.recording);
  } else {
    add("Recording", s.recording);
    if (!parts.length) {
      add("Microphone", s.voice);
      add("Call audio", s.system);
    }
  }
  return parts.length ? parts.join(", ") : null;
}

function machineText(m: MachineFacts): string | null {
  const parts: string[] = [];
  if (m.power_source) parts.push(`Power ${POWER[m.power_source] ?? m.power_source}`);
  if (m.thermal_state) parts.push(`heat ${HEAT[m.thermal_state] ?? m.thermal_state}`);
  return parts.length ? `${parts.join(", ")}.` : null;
}

/** The stages of an attempt as "Label time" parts. Two adjacent stages with one label
 * become one part with the summed time, so "Transcribing" and "Transcribing" read as one
 * step. Stages with no time are left out first, so they do not keep two steps apart. */
function stageParts(a: AttemptFacts): string[] {
  const parts: { label: string; secs: number }[] = [];
  for (const s of a.stages) {
    if (s.wall_secs == null) continue;
    const label = STATE[s.state] ?? s.stage ?? s.state;
    const last = parts[parts.length - 1];
    if (last && last.label === label) last.secs += s.wall_secs;
    else parts.push({ label, secs: s.wall_secs });
  }
  return parts.map((p) => `${p.label} ${span(p.secs * 1000)}`);
}

/** What a user reads for each fixed reason name of jobfacts.rs (`REJECT_REASONS`). A name that
 * is not here, for example the free text that an older Margin kept, shows as it is. */
const REJECT_LABELS: Record<string, string> = {
  settings_or_hints: "settings or hints changed",
  not_group_boundary: "edges not at a decode-group boundary",
  audio_differs: "audio differs",
  overlap: "overlaps an earlier piece",
  range: "range is empty or past the audio",
  other: "other reason",
};

export function rejectLabel(reason: string): string {
  return REJECT_LABELS[reason] ?? reason;
}

function attemptLines(a: AttemptFacts): string[] {
  const lines: string[] = [];
  const head: string[] = [];
  if (a.outcome) head.push(a.outcome);
  if (a.wall_secs != null) head.push(`in ${span(a.wall_secs * 1000)}`);
  if (a.asleep_secs != null && a.asleep_secs > ASLEEP_SECS) head.push(`(${minutes(a.asleep_secs)} asleep)`);
  if (head.length) lines.push(`${head.join(" ")}.`);
  const stages = stageParts(a);
  if (stages.length) lines.push(`${stages.join(", ")}.`);
  const c = a.checkpoint;
  if (c.offered > 0) {
    const why = Object.entries(c.rejected_by_reason).map(([reason, n]) => `${n} ${rejectLabel(reason)}`);
    lines.push(
      `${c.offered} pieces offered, ${c.accepted} accepted, ${c.rejected} refused${why.length ? ` (${why.join(", ")})` : ""}.`,
    );
  }
  return lines;
}

/** The rows of the Details panel. Empty when the facts have nothing to show. */
export function factRows(f: JobFacts | null | undefined, device = "Mac"): FactRow[] {
  if (!f) return [];
  const rows: FactRow[] = [];
  const row = (label: string, lines: (string | null)[]) => {
    const kept = lines.filter((l): l is string => !!l);
    if (kept.length) rows.push({ label, lines: kept });
  };
  row("Model", [f.model, slowText(f.model, f.compute_per_sec, device)]);
  row("Audio", [audioText(f.kind, f.recording.audio_secs)]);

  const r = f.rolling;
  const total = mainSecs(f.kind, f.recording.audio_secs);
  const covered = mainSecs(f.kind, r.covered_secs);
  if (!r.on) {
    row("During the meeting", ["Transcribe during the meeting was off."]);
  } else {
    row("During the meeting", [
      covered != null && total != null && total > 0
        ? `Covered ${span(covered * 1000)} of ${span(total * 1000)}.`
        : `${r.pieces} pieces made.`,
      r.failed || r.redone ? `${r.failed} failed, ${r.redone} done again.` : null,
      r.stopped ? `Stopped: ${r.stopped}.` : null,
    ]);
  }
  for (const a of f.attempts) row(f.attempts.length > 1 ? `Try ${a.number}` : "Processing", attemptLines(a));
  if (f.asleep_secs != null && f.asleep_secs > ASLEEP_SECS) {
    row("Asleep", [`The ${device} was asleep for ${minutes(f.asleep_secs)}.`]);
  }
  row("At Start", [machineText(f.recording.at_start)]);
  row("At Stop", [machineText(f.recording.at_stop)]);
  return rows;
}
