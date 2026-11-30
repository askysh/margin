// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import { keyGoesToNotes, type KeyFacts } from "./notesFocus";

const base: KeyFacts = { key: "a", defaultPrevented: false, composing: false, meta: false, ctrl: false, alt: false, inEditable: false, onBarePage: false };
const press = (patch: Partial<KeyFacts>) => keyGoesToNotes({ ...base, ...patch });

describe("keyGoesToNotes", () => {
  test("a printable key with nothing to type in goes to the notes", () => {
    expect(press({})).toBe(true);
    expect(press({ key: "é" })).toBe(true);
  });

  test("shortcuts and other keys stay out", () => {
    expect(press({ meta: true })).toBe(false);
    expect(press({ ctrl: true })).toBe(false);
    expect(press({ alt: true })).toBe(false);
    expect(press({ key: "Enter" })).toBe(false);
    expect(press({ key: "Escape" })).toBe(false);
    expect(press({ key: "ArrowDown" })).toBe(false);
  });

  test("a field that takes text keeps its key", () => {
    expect(press({ inEditable: true })).toBe(false);
  });

  test("a handled key and a composing key stay out", () => {
    expect(press({ defaultPrevented: true })).toBe(false);
    expect(press({ composing: true })).toBe(false);
  });

  test("Space goes to the notes only from a bare page", () => {
    expect(press({ key: " ", onBarePage: true })).toBe(true);
    expect(press({ key: " ", onBarePage: false })).toBe(false);
  });
});
