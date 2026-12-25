import type { Job } from "./api";
import type { Selection } from "./App";
import { meetingFileReady } from "./util";

/** A job that is over. A failed job is over too, but the sidebar keeps it (see `listedJobs`). */
const DONE: Job["state"][] = ["complete", "failed", "needs-review"];

/** A job that is still working. */
export const isActiveJob = (j: Job) => !DONE.includes(j.state);

/** The jobs the sidebar lists: the ones still working, and the ones that failed until the
 * user retries or dismisses them. A failed job must not vanish, because its notification
 * sends the user here. A complete job is a meeting row. A job that needs review is one too. */
export function listedJobs(jobs: Job[]): Job[] {
  return jobs.filter((j) => isActiveJob(j) || (j.state === "failed" && !j.dismissed));
}

/** What a click on a job row opens. */
export function jobSelection(j: Job): Selection {
  return meetingFileReady(j) ? { type: "meeting", path: j.output_path, jobId: j.id } : { type: "processing", jobId: j.id, notes: "", title: j.title };
}

/** The part of Settings that an error of a job names, for a button that opens it. */
export function settingsOf(error: string | null | undefined): "transcription" | "general" | null {
  if (error?.includes("Settings → Transcription")) return "transcription";
  return error?.includes("Settings → General") ? "general" : null;
}
