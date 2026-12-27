// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import type { Job, JobState } from "./api";
import { jobSelection, listedJobs, settingsOf } from "./jobs";

const job = (id: string, state: JobState, extra: Partial<Job> = {}): Job => ({
  id, title: "T", state, stage: null, output_path: null, created_at: "2026-01-01T00:00:00Z",
  error: null, draft: null, recording_started_at: null, recording_finished_at: null, ready_at: null,
  dismissed: false, ...extra,
});

describe("listedJobs", () => {
  test("shows a job that is working", () => {
    for (const s of ["queued", "transcribing", "transcript-only", "diarizing", "summarizing", "saving"] as const) {
      expect(listedJobs([job("a", s)]).length).toBe(1);
    }
  });

  test("hides a complete job and a job that needs review", () => {
    expect(listedJobs([job("a", "complete"), job("b", "needs-review")])).toEqual([]);
  });

  test("shows a failed job", () => {
    expect(listedJobs([job("a", "failed", { error: "x" })]).map((j) => j.id)).toEqual(["a"]);
  });

  test("hides a failed job that the user dismissed", () => {
    expect(listedJobs([job("a", "failed", { dismissed: true })])).toEqual([]);
  });

  test("a retried job is listed as working again", () => {
    expect(listedJobs([job("a", "queued", { dismissed: false })]).length).toBe(1);
  });

  test("keeps the order", () => {
    const ids = listedJobs([job("a", "queued"), job("b", "complete"), job("c", "failed")]).map((j) => j.id);
    expect(ids).toEqual(["a", "c"]);
  });
});

describe("jobSelection", () => {
  test("opens the processing view for a failed job", () => {
    expect(jobSelection(job("a", "failed"))).toEqual({ type: "processing", jobId: "a", notes: "", title: "T" });
  });

  test("opens the meeting once its file is ready", () => {
    expect(jobSelection(job("a", "summarizing", { output_path: "/m.md" }))).toEqual({ type: "meeting", path: "/m.md", jobId: "a" });
  });
});

test("a failed job opens the part of Settings that its error names", () => {
  expect(settingsOf("Download the model in Settings → Transcription, then click Try again.")).toBe("transcription");
  expect(settingsOf("Choose another one in Settings → General.")).toBe("general");
  expect(settingsOf("Something else.")).toBeNull();
  expect(settingsOf(null)).toBeNull();
});
