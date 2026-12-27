import { describe, expect, test } from "bun:test";
import type { MeetingDetail } from "./api";
import { meetingMarkdown } from "./meetingMarkdown";
import { addReport, existingQuestion, jobTitle, noteParagraphs, reportTitle, type AddOutcome } from "./added";

const added = (id: string, note = false): AddOutcome => ({ result: "added", name: `${id}.m4a`, job_id: id, note });
const first = { title: "Budget review", path: "/m/budget.md", job_id: "j0" };

describe("the report after adding recordings", () => {
  test("one new file is followed, and says nothing", () => {
    expect(addReport([added("j1")])).toEqual({ lines: [], toast: null, follow: "j1", added: 1 });
  });
  test("several new files give one sentence", () => {
    const r = addReport([added("j1"), added("j2"), added("j3")]);
    expect(r.follow).toBeNull();
    expect(r.toast).toBe("3 recordings added. Margin works on them one at a time.");
  });
  test("a file from before says so and offers the first one", () => {
    const r = addReport([{ result: "duplicate", name: "copy.m4a", first }]);
    expect(r.lines).toEqual([{ text: "“copy.m4a” is in Margin already, as “Budget review”.", open: first }]);
    expect(reportTitle(r)).toBe("You added this recording before");
  });
  test("a refused file is never silent, also between files that were added", () => {
    const r = addReport([added("j1"), { result: "refused", name: "voice.opus", reason: "is Opus audio. Install ffmpeg." }]);
    expect(r.lines).toEqual([{ text: "“voice.opus” is Opus audio. Install ffmpeg." }]);
    expect(r.toast).toBeNull();
    expect(r.follow).toBeNull();
    expect(reportTitle(r)).toBe("1 added, 1 not added");
  });
  test("a recording that was added in part says how much is missing", () => {
    const part: AddOutcome = { result: "added", name: "talk.m4a", job_id: "j1", note: false, missing: "is damaged or not complete." };
    const one = addReport([part]);
    expect(one.lines).toEqual([{ text: "“talk.m4a” is damaged or not complete.", inPart: true }]);
    expect(one.follow).toBe("j1");
    expect(reportTitle(one)).toBe("A part of the recording is missing");
    expect(addReport([part, added("j2")]).toast).toBeNull();
    const mixed = addReport([part, { result: "refused", name: "a.m4a", reason: "is empty." }]);
    expect(reportTitle(mixed)).toBe("1 added, 1 not added");
  });
  test("titles for failures only", () => {
    const no = (name: string): AddOutcome => ({ result: "not-now", name, reason: "is still being written." });
    expect(reportTitle(addReport([no("a.m4a")]))).toBe("The recording was not added");
    expect(reportTitle(addReport([no("a.m4a"), no("b.m4a")]))).toBe("2 recordings were not added");
  });
});

test("a job with no title shows the file name", () => {
  expect(jobTitle({ title: null, added: { name: "Recording 4.m4a", note: true } })).toBe("Recording 4.m4a");
  expect(jobTitle({ title: "Budget", added: { name: "x.m4a", note: false } })).toBe("Budget");
  expect(jobTitle({ title: null, added: null })).toBe("New meeting");
});

test("the text of a note has no times, and a pause starts a paragraph", () => {
  const secs = (ts: string) => ts.split(":").reduce((n, p) => n * 60 + Number(p), 0);
  const turns = [
    { ts: "0:00", text: "Buy seeds for the garden." },
    { ts: "0:04", text: " Ask Daniel about the fence. " },
    { ts: "0:06", text: "" },
    { ts: "0:40", text: "And call the bank." },
  ];
  expect(noteParagraphs(turns, secs)).toEqual(["Buy seeds for the garden. Ask Daniel about the fence.", "And call the bank."]);
  expect(noteParagraphs([], secs)).toEqual([]);
});

test("the question about old files says how many", () => {
  expect(existingQuestion(12).text).toContain("There are 12 recordings");
  expect(existingQuestion(12).add).toBe("Add all 12");
  expect(existingQuestion(1).text).toContain("There is 1 recording ");
});

test("the copy of a whole Note has paragraphs, and no times and no speakers", () => {
  const note = { title: "Idea", kind: "memo", date: null, duration: null, attendees: [], sections: [], action_items: [], transcript: [{ speaker: "SPEAKER_0", ts: "0:00", text: "First part." }, { speaker: "SPEAKER_0", ts: "0:03", text: "More of it." }, { speaker: null, ts: "1:00", text: "Another part." }] };
  expect(meetingMarkdown(note as unknown as MeetingDetail, new Map(), "- mine")).toBe("# Idea\n\n## Notes\n\n- mine\n\nFirst part. More of it.\n\nAnother part.\n");
});
