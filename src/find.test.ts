// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import { bestBlock, noteLine, plainText } from "./find";

describe("plainText", () => {
  test("drops the Markdown marks that the page does not show", () => {
    expect(plainText("- The **beta** moves to `Thursday`")).toBe("the beta moves to thursday");
    expect(plainText("- [ ] @Maya Chen: send the deck")).toBe("@maya chen: send the deck");
    expect(plainText("> see [the plan](plan.md) _now_")).toBe("see the plan now");
    expect(plainText("## Open   Questions")).toBe("open questions");
    // An underscore inside a word is a part of the word.
    expect(plainText("rename margin_home_dir")).toBe("rename margin_home_dir");
  });
});

describe("bestBlock", () => {
  test("takes the smallest part that has the whole line", () => {
    const blocks = ["The beta moves. Onboarding stays.", "Onboarding stays.", "Pricing"];
    expect(bestBlock("- Onboarding stays.", blocks)).toBe(1);
    expect(bestBlock("The beta moves.", blocks)).toBe(0);
  });

  test("takes the longest part that the line has, when no part has the line", () => {
    expect(bestBlock("- [ ] @Maya Chen: send the deck (due Friday)", ["Copy", "send the deck", "Maya Chen · due Friday"])).toBe(1);
    expect(bestBlock("zebra", ["a", "b"])).toBe(-1);
    expect(bestBlock("", ["a"])).toBe(-1);
  });
});

describe("noteLine", () => {
  const notes = "- beta on Thursday\n- call the vendor\n- call the vendor again";

  test("finds the same line first", () => {
    expect(noteLine(notes, "- call the vendor")).toEqual({ from: 19, to: 36 });
  });

  test("finds a line that the window shows a little differently", () => {
    expect(noteLine(notes, "* Beta on  Thursday")).toEqual({ from: 0, to: 18 });
    expect(noteLine(notes, "- pricing")).toBeNull();
  });
});
