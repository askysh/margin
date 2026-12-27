// What the page says after the user adds recordings (DECISIONS.md D108). Pure functions, so
// `bun test` covers them. The backend's part is src-tauri/src/added.rs.
import type { Job } from "./api";
import { APP_NAME } from "./platform";

/** The audio types that the file dialog offers. The backend decides (audiofile.rs). */
export const AUDIO_TYPES = ["m4a", "mp3", "wav", "aac", "ogg", "oga", "opus"];

/** Where the recording that Margin has already is. `path` is null while it has no file. */
export interface FirstCopy {
  title: string | null;
  path: string | null;
  job_id: string;
}

/** What happened to one file. `reason` completes a sentence that starts with the name, and so
 * does `missing`, which says that Margin could read only a part of a file that it added. */
export type AddOutcome =
  | { result: "added"; name: string; job_id: string; note: boolean; missing?: string }
  | { result: "duplicate"; name: string; first: FirstCopy | null }
  | { result: "refused" | "not-now"; name: string; reason: string };

export interface AddLine {
  text: string;
  /** Set for a recording that Margin has already: what "Open it" opens. */
  open?: FirstCopy;
  /** The recording was added, but not all of it. */
  inPart?: true;
}

export interface AddReport {
  /** The files that were not added, or not in full, each with its reason. */
  lines: AddLine[];
  /** One sentence when every file was added and there is more than one. */
  toast: string | null;
  /** The job to follow, when exactly one file was given and it was added. */
  follow: string | null;
  added: number;
}

export function addReport(outcomes: AddOutcome[]): AddReport {
  const added = outcomes.filter((o) => o.result === "added");
  const lines = outcomes.flatMap((o): AddLine[] => {
    if (o.result === "added") return o.missing ? [{ text: `“${o.name}” ${o.missing}`, inPart: true }] : [];
    if (o.result !== "duplicate") return [{ text: `“${o.name}” ${o.reason}` }];
    const title = o.first?.title;
    return [{ text: `“${o.name}” is in ${APP_NAME} already${title ? `, as “${title}”` : ""}.`, open: o.first ?? undefined }];
  });
  return {
    lines,
    toast: added.length > 1 && lines.length === 0 ? `${added.length} recordings added. ${APP_NAME} works on them one at a time.` : null,
    follow: outcomes.length === 1 && added.length === 1 ? added[0].job_id : null,
    added: added.length,
  };
}

/** The heading of the report. */
export function reportTitle(report: AddReport): string {
  const left = report.lines.filter((l) => !l.inPart).length;
  if (left === 0) return report.lines.length > 1 ? `Parts of ${report.lines.length} recordings are missing` : "A part of the recording is missing";
  if (report.added > 0) return `${report.added} added, ${left} not added`;
  if (left > 1) return `${left} recordings were not added`;
  return report.lines[0]?.open ? "You added this recording before" : "The recording was not added";
}

/** A short recording of one voice. Core calls it a memo, and the app says Note. */
export const isNote = (m: { kind: string }) => m.kind === "memo";

/** The title of a job. An added recording with no title yet shows its file name. */
export const jobTitle = (j: Pick<Job, "title" | "added">) => j.title || j.added?.name || "New meeting";

/** The text of a Note: the words without speakers and times, in one paragraph for each
 * pause. Core starts a line about every sentence, so a paragraph takes a few lines. */
export function noteParagraphs(turns: { ts: string; text: string }[], seconds: (ts: string) => number): string[] {
  const PAUSE = 12;
  const LONG = 420;
  const out: string[] = [];
  let last = -Infinity;
  for (const t of turns) {
    const at = seconds(t.ts);
    const text = t.text.trim();
    if (!text) continue;
    const current = out[out.length - 1];
    if (current === undefined || at - last > PAUSE || current.length > LONG) out.push(text);
    else out[out.length - 1] = `${current} ${text}`;
    last = at;
  }
  return out;
}

/** The question about recordings that are in the phone folder before the switch goes on. */
export function existingQuestion(n: number): { text: string; add: string; skip: string } {
  const one = n === 1;
  return {
    text: one
      ? "There is 1 recording in this folder already. Add it too, or only new ones from now on?"
      : `There are ${n} recordings in this folder already. Add them too, or only new ones from now on?`,
    add: one ? "Add it" : `Add all ${n}`,
    skip: "Only new ones",
  };
}
