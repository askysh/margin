// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import type { MeetingDetail, Speaker } from "./api";
import { speakerTones } from "./speakerColors";

const person = (labels: string[], rest: Partial<Speaker> = {}): Speaker => ({ label: labels[0], labels, name: null, display: labels[0], unsure: false, you: false, turns: 1, ...rest });
const meeting = (order: string[], speakers: Speaker[]) => ({ speakers, transcript: order.map((speaker) => ({ speaker, ts: "0:00", text: "hello", source: null })) }) as unknown as MeetingDetail;

describe("speakerTones", () => {
  test("you are green, unsure lines are grey, and every label of a person has one colour", () => {
    const tones = speakerTones(meeting(["SPEAKER_0", "SPEAKER_2", "SYSTEM", "MICROPHONE"], [
      person(["SPEAKER_0", "MICROPHONE"], { you: true }),
      person(["SPEAKER_2"]),
      person(["SYSTEM"], { unsure: true }),
    ]));
    expect(Object.fromEntries(tones)).toEqual({ SPEAKER_0: "tone-you", MICROPHONE: "tone-you", SPEAKER_2: "tone-1", SYSTEM: "tone-unsure" });
  });

  test("the colours follow the first line and repeat after six", () => {
    const labels = Array.from({ length: 8 }, (_, i) => `SPEAKER_${i + 2}`);
    // The list of speakers can be in another order than the lines.
    const tones = speakerTones(meeting(labels, [...labels].reverse().map((l) => person([l]))));
    expect(labels.map((l) => tones.get(l))).toEqual(["tone-1", "tone-2", "tone-3", "tone-4", "tone-5", "tone-6", "tone-1", "tone-2"]);
  });

  test("a rename does not move the colour of anyone", () => {
    const before = speakerTones(meeting(["SPEAKER_2", "SYSTEM", "SPEAKER_3"], [person(["SPEAKER_2"]), person(["SPEAKER_3"]), person(["SYSTEM"], { unsure: true })]));
    const after = speakerTones(meeting(["SPEAKER_2", "Maya Chen", "SPEAKER_3"], [person(["SPEAKER_2"]), person(["Maya Chen"]), person(["SPEAKER_3"])]));
    expect([before.get("SPEAKER_2"), before.get("SPEAKER_3")]).toEqual([after.get("SPEAKER_2"), after.get("SPEAKER_3")]);
    expect(after.get("Maya Chen")).toBe("tone-2");
  });
});
