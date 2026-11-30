import { describe, expect, test } from "bun:test";
import { syncNote } from "./sync";

describe("syncNote", () => {
  test("OneDrive keeps its short sentence", () => {
    expect(syncNote("onedrive")).toBe("This folder is in OneDrive. OneDrive can upload your recordings.");
  });
  test("iCloud says what leaves the Mac, the size and the conflict copy", () => {
    const text = syncNote("icloud");
    expect(text).toContain("iCloud");
    expect(text).toContain("leave this Mac");
    expect(text).toContain("350 MB");
    expect(text).toContain("conflict copy");
  });
});
