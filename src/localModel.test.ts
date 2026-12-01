// Run with `bun test`.
import { describe, expect, test } from "bun:test";
import { localModelLine } from "./localModel";

describe("localModelLine", () => {
  test("a missing file asks for one and cannot be used", () => {
    expect(localModelLine("missing", false)).toEqual({ status: "Not added.", action: "Choose file…", canUse: false });
    expect(localModelLine(undefined, false).status).toBe("Not added.");
  });

  test("an invalid file says so and asks again", () => {
    const line = localModelLine("invalid", true);
    expect(line.status).toContain("Choose it again");
    expect(line.canUse).toBe(false);
  });

  test("a ready file can be used, and says when it is in use", () => {
    expect(localModelLine("ready", false)).toEqual({ status: "Ready.", action: "Replace file…", canUse: true });
    expect(localModelLine("ready", true)).toEqual({ status: "Ready. In use.", action: "Replace file…", canUse: false });
  });
});
