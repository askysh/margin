import { describe, expect, test } from "bun:test";
import type { Voice } from "./api";
import { voiceHelp, voicesNote } from "./voices";

const voice = (name: string, standing: Voice["standing"]): Voice => ({ slug: name.toLowerCase(), name, samples: 2, standing });

describe("the line under the saved voices", () => {
  test("says nothing when all voices are known", () => {
    expect(voicesNote([], true)).toBeNull();
    expect(voicesNote([voice("Priya", "known")], true)).toBeNull();
  });
  test("counts the voices that wait, and names nobody before the end", () => {
    expect(voicesNote([voice("Priya", "waits"), voice("Sam", "name-again")], true)).toStartWith("Margin makes 1 saved voice again");
    expect(voicesNote([voice("Priya", "waits"), voice("Sam", "waits")], true)).toContain("2 saved voices");
  });
  test("says at the end who must be named once more", () => {
    const people = ["Priya", "Sam", "Asha"].map((n) => voice(n, "name-again"));
    expect(voicesNote([voice("Maya", "known"), people[0]], true)).toBe("Margin couldn't make the voice of Priya again. Name this person once more in a new meeting.");
    expect(voicesNote(people, true)).toBe("Margin couldn't make the voice of Priya, Sam and Asha again. Name each of them once more in a new meeting.");
  });
  test("says nothing while speakers are not separated", () => expect(voicesNote([voice("Priya", "waits")], false)).toBeNull());
  test("each row says where the voice stands", () => {
    expect(["known", "waits", "name-again"].map((s) => voiceHelp(voice("Priya", s as Voice["standing"])))).toEqual(["2 samples", "Not recognized yet", "Not recognized until you name this person once more"]);
  });
});
