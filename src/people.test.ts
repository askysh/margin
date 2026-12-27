// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import type { Speaker } from "./api";
import { foldPeople, isYou, meetingPeople, personAddress, personName, samePerson, renameChoices } from "./people";

describe("personName", () => {
  test.each([
    ["daniel.okafor@example.com", "Daniel Okafor"],
    ["maya_chen@example.com", "Maya Chen"],
    ["daniel-okafor+calendar@example.com", "Daniel Okafor"],
    ["d.okafor2@example.com", "D Okafor"],
    ["maya.o'chen@example.com", "Maya O'Chen"],
    ["mailto:mc@example.com", "Mc"],
    ["MayaChen@example.com", "MayaChen"],
    ["accounts-receivable@example.org", "Accounts Receivable"],
    ["Daniel Okafor <daniel@example.com>", "Daniel Okafor"],
    ['"Okafor, Daniel" <daniel@example.com>', "Okafor, Daniel"],
    ["<daniel@example.com>", "Daniel"],
  ])("%s reads as %s", (raw, name) => expect(personName(raw)).toBe(name));

  test("leaves a name as the calendar gave it", () => {
    for (const name of ["Daniel Okafor", "माया चेन", "マヤ チェン", "de la Chen", "Room 4"]) expect(personName(name)).toBe(name);
  });

  test("keeps an address that has no letters before the @", () => {
    expect(personName("12345@example.com")).toBe("12345@example.com");
  });
});

test("personAddress finds the address for the tooltip", () => {
  expect(personAddress("Daniel Okafor <daniel@example.com>")).toBe("daniel@example.com");
  expect(personAddress("mailto:daniel@example.com")).toBe("daniel@example.com");
  expect(personAddress("Daniel Okafor")).toBeNull();
});

describe("isYou", () => {
  test("matches your name, and an address with your full name in it", () => {
    for (const raw of ["Maya Chen", "maya chen", "maya.chen@example.com", "mchen.maya@example.com", "hq.mayachen@example.com"]) expect(isYou(raw, "Maya Chen")).toBe(true);
    expect(isYou("माया चेन", "माया चेन")).toBe(true);
    expect(isYou("maya@example.com", "Maya")).toBe(true);
  });

  test("does not take another person for you", () => {
    for (const raw of ["maya.okafor@example.com", "Maya", "chen@example.com"]) expect(isYou(raw, "Maya Chen")).toBe(false);
    expect(isYou("maya.okafor@example.com", "Maya")).toBe(false);
    expect(isYou("dalia.mi@example.com", "Al Mi")).toBe(false);
    expect(isYou("maya.chen@example.com", "")).toBe(false);
  });
});

describe("samePerson", () => {
  test("a name and its address are one person, two addresses are two", () => {
    expect(samePerson("Daniel Okafor", "daniel.okafor@example.com")).toBe(true);
    expect(samePerson("DANIEL@example.com", "daniel@example.com")).toBe(true);
    expect(samePerson("maya@a.example", "maya@b.example")).toBe(false);
    expect(samePerson("Daniel", "Daniel Okafor")).toBe(false);
  });
});

describe("meetingPeople", () => {
  test("shows each person once, with you last", () => {
    const people = meetingPeople(["maya.chen@example.com", "daniel.okafor@example.com", " ", "Daniel Okafor", "Lena"], "Maya Chen");
    expect(people).toEqual([
      { raw: "daniel.okafor@example.com", name: "Daniel Okafor", address: "daniel.okafor@example.com" },
      { raw: "Lena", name: "Lena", address: null },
      { raw: "maya.chen@example.com", name: "You", address: "maya.chen@example.com" },
    ]);
  });

  test("a long list folds, and never to hide one name", () => {
    const list = (n: number) => meetingPeople(Array.from({ length: n }, (_, i) => `Person ${i}`), "");
    expect(foldPeople(list(6), false).hidden).toBe(0);
    expect(foldPeople(list(12), false)).toMatchObject({ hidden: 7, shown: { length: 5 } });
    expect(foldPeople(list(12), true)).toMatchObject({ hidden: 0, shown: { length: 12 } });
  });
});

describe("renameChoices", () => {
  const speaker = (name: string | null, you = false): Speaker => ({ label: name ?? "SPEAKER_2", labels: [name ?? "SPEAKER_2"], name, display: name ?? "Speaker 1", unsure: false, you, place: null, turns: 1 });
  const attendees = ["Maya Chen", "daniel.okafor@example.com", "Priya Raman <priya@example.com>", "12345@example.com"];

  test("offers the people who no speaker has yet, by name", () => {
    const you = speaker(null, true);
    const them = speaker(null);
    expect(renameChoices(attendees, "Maya Chen", [you, them], them)).toEqual(["Daniel Okafor", "Priya Raman"]);
    const named = speaker("priya  raman");
    expect(renameChoices(attendees, "Maya Chen", [you, named, them], them)).toEqual(["Daniel Okafor"]);
  });

  test("your name is offered for your own lines, and when no speaker is you", () => {
    const you = speaker(null, true);
    expect(renameChoices(attendees, "Maya Chen", [you], you)).toEqual(["Daniel Okafor", "Priya Raman", "Maya Chen"]);
    const room = speaker(null);
    expect(renameChoices(attendees, "Maya Chen", [room], room)).toContain("Maya Chen");
  });

  test("one name shows once, and a meeting with no people offers none", () => {
    const them = speaker(null);
    expect(renameChoices(["sam@example.com", "sam@example.org"], "", [them], them)).toEqual(["Sam"]);
    expect(renameChoices([], "Maya Chen", [them], them)).toEqual([]);
  });
});
