// What a home page lists (DECISIONS.md D123, D140): the meetings of today, or the last few when
// today has none. Each place of the sidebar has its page. A hidden meeting shows on the page of
// Hidden only.
import type { Folder, Job, MeetingSummary } from "./api";
import type { Selection } from "./App";
import { jobSelection, listedJobs } from "./jobs";
import { durationText, span } from "./times";
import { NOT_SORTED, onHomeOf, type Place } from "./folders";

/** How many meetings show on a day that has none. */
export const RECENT = 4;

export interface HomeRow {
  key: string;
  title: string;
  /** When it started, to sort and to show. Null for a meeting with no date. */
  at: Date | null;
  length: string;
  /** The folder's id, or "" for Not sorted. */
  folder: string;
  state: "ready" | "processing" | "failed";
  open: Selection;
}

export interface HomeList {
  today: HomeRow[];
  /** Only when today has none. */
  recent: HomeRow[];
}

export function homeList(meetings: MeetingSummary[], jobs: Job[], now: Date, place: Place, folders: Folder[]): HomeList {
  const listed = listedJobs(jobs);
  const paths = new Set(meetings.map((m) => m.path));
  const jobOf = new Map(listed.flatMap((j) => (j.output_path ? [[j.output_path, j] as const] : [])));

  const fromMeetings: HomeRow[] = meetings.map((m) => {
    const job = jobOf.get(m.path);
    return {
      key: m.path,
      title: m.title,
      at: date(m.date),
      length: durationText(m.duration),
      // The file waits in Not sorted until the job ends. The job can know where it goes.
      folder: m.folder || job?.folder || NOT_SORTED,
      state: job ? jobState(job) : "ready",
      open: job ? jobSelection(job) : { type: "meeting", path: m.path },
    };
  });
  // A recording that has no meeting file yet.
  const fromJobs: HomeRow[] = listed
    .filter((j) => !j.output_path || !paths.has(j.output_path))
    .map((j) => {
      const from = date(j.recording_started_at);
      const to = date(j.recording_finished_at);
      return {
        key: j.id,
        title: j.title || "New meeting",
        at: from ?? date(j.created_at),
        length: from && to ? span(to.getTime() - from.getTime()) : "",
        folder: j.folder ?? NOT_SORTED,
        state: jobState(j),
        open: jobSelection(j),
      };
    });

  const all = [...fromJobs, ...fromMeetings].filter((r) => onHomeOf(place, r.folder, folders)).sort((a, b) => (b.at?.getTime() ?? 0) - (a.at?.getTime() ?? 0));
  const day = now.toDateString();
  const today = all.filter((r) => r.at?.toDateString() === day);
  // A job from another day that is still working belongs on the page: it is what you wait for.
  const waiting = all.filter((r) => r.state !== "ready" && r.at?.toDateString() !== day);
  if (today.length > 0) return { today: [...today, ...waiting], recent: [] };
  return { today: waiting, recent: all.filter((r) => r.state === "ready").slice(0, RECENT) };
}

const jobState = (j: Job): HomeRow["state"] => (j.state === "failed" ? "failed" : "processing");

function date(iso: string | null): Date | null {
  if (!iso) return null;
  const d = new Date(iso);
  return isNaN(d.getTime()) ? null : d;
}
