// Run with `bun test`. Which place each voice has is tested in people.rs.
import { describe, expect, test } from "bun:test";
import type { MeetingDetail, Speaker } from "./api";
import { speakerTones } from "./speakerColors";

const person = (labels: string[], place: number | null, you = false): Speaker => ({ label: labels[0], labels, name: null, display: labels[0], unsure: !you && place === null, you, place, turns: 1 });
const tones = (speakers: Speaker[]) => Object.fromEntries(speakerTones({ speakers } as unknown as MeetingDetail));

describe("speakerTones", () => {
  test("you are green, unsure lines are grey, and every label of a person has one colour", () => {
    const got = tones([person(["SPEAKER_0", "MICROPHONE"], null, true), person(["SPEAKER_2", "SPEAKER_3"], 0), person(["SYSTEM"], null)]);
    expect(got).toEqual({ SPEAKER_0: "tone-you", MICROPHONE: "tone-you", SPEAKER_2: "tone-1", SPEAKER_3: "tone-1", SYSTEM: "tone-unsure" });
  });

  test("the colour comes from the place of the voice, and repeats after six", () => {
    const got = tones([0, 2, 5, 6, 7].map((place) => person([`voice-${place}`], place)));
    expect(Object.values(got)).toEqual(["tone-1", "tone-3", "tone-6", "tone-1", "tone-2"]);
  });
});
