import { describe, expect, test } from "bun:test";
import { folderChoice, sourceLine, updatedText } from "./calendars";

describe("the state of a calendar", () => {
  test("says when it was updated", () => {
    const at = (secs: number | null) => updatedText(secs === null ? null : 1_000_000 - secs, 1_000_000);
    expect(at(null)).toBe("Not updated yet");
    expect(at(20)).toBe("Updated just now");
    expect(at(-60)).toBe("Updated just now");
    expect(at(60)).toBe("Updated 1 minute ago");
    expect(at(59 * 60)).toBe("Updated 59 minutes ago");
    expect(at(3600)).toBe("Updated 1 hour ago");
    expect(at(3 * 24 * 3600)).toBe("Updated 3 days ago");
  });
  test("names the kind of source", () => {
    const line = (kind: "system" | "link" | "google", provider: string) => sourceLine({ kind, provider, updated: 0 }, 0);
    expect(line("google", "Google")).toBe("Google account. Updated just now.");
    expect(line("link", "Outlook")).toBe("Outlook link. Updated just now.");
    expect(line("link", "Calendar link")).toBe("Link. Updated just now.");
    expect(line("system", "macOS")).toBe("Every calendar that you added in System Settings.");
  });
});

describe("the folder of a calendar", () => {
  test("shows no folder when the folder is gone", () => {
    const folders = [{ id: "w" }];
    expect(folderChoice("invites", folders)).toBe("invites");
    expect(folderChoice("none", folders)).toBe("none");
    expect(folderChoice("folder:w", folders)).toBe("folder:w");
    expect(folderChoice("folder:old", folders)).toBe("none");
  });
});
