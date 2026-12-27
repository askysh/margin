// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import { nextSpeed, playerKey, storedSpeed, type KeyPress } from "./playerKeys";

const press = (key: string, at: Partial<KeyPress> = {}): KeyPress => ({ key, modified: false, repeat: false, tag: "body", type: "", editable: false, byKeyboard: false, inPopup: false, ...at });

describe("playerKey", () => {
  test("Space plays, and the arrows go back and forward", () => {
    expect(playerKey(press(" "))).toBe("toggle");
    expect(playerKey(press("ArrowLeft"))).toBe("back");
    expect(playerKey(press("ArrowRight"))).toBe("forward");
    expect(playerKey(press("a"))).toBeNull();
  });

  test("takes no key from a text field", () => {
    for (const at of [{ tag: "textarea" }, { tag: "input", type: "text" }, { tag: "input", type: "" }, { tag: "select" }, { tag: "div", editable: true }]) {
      expect(playerKey(press(" ", at))).toBeNull();
      expect(playerKey(press("ArrowLeft", at))).toBeNull();
    }
  });

  test("leaves a checkbox and a popup alone", () => {
    expect(playerKey(press(" ", { tag: "input", type: "checkbox" }))).toBeNull();
    expect(playerKey(press(" ", { tag: "button", inPopup: true }))).toBeNull();
  });

  test("Space presses a button that the keyboard is on, and plays after a click", () => {
    expect(playerKey(press(" ", { tag: "button", byKeyboard: true }))).toBeNull();
    expect(playerKey(press(" ", { tag: "button" }))).toBe("toggle");
    // An arrow presses no button.
    expect(playerKey(press("ArrowRight", { tag: "button", byKeyboard: true }))).toBe("forward");
  });

  test("works on the position slider", () => {
    expect(playerKey(press(" ", { tag: "input", type: "range", byKeyboard: true }))).toBe("toggle");
    expect(playerKey(press("ArrowLeft", { tag: "input", type: "range" }))).toBe("back");
  });

  test("ignores a modified key and a held Space", () => {
    expect(playerKey(press(" ", { modified: true }))).toBeNull();
    expect(playerKey(press("ArrowLeft", { modified: true }))).toBeNull();
    expect(playerKey(press(" ", { repeat: true }))).toBeNull();
    expect(playerKey(press("ArrowRight", { repeat: true }))).toBe("forward");
  });
});

describe("speed", () => {
  test("steps through the choices and starts again", () => {
    expect([1, 1.25, 1.5, 2].map(nextSpeed)).toEqual([1.25, 1.5, 2, 1]);
  });

  test("reads only a speed that is a choice", () => {
    expect(storedSpeed("1.5")).toBe(1.5);
    expect(storedSpeed(null)).toBe(1);
    expect(storedSpeed("9")).toBe(1);
    expect(storedSpeed("fast")).toBe(1);
  });
});
