import { expect, test } from "bun:test";
import { speakerModelNote } from "./speakerModel";

test("the line about the speaker model is there only while the new one is missing", () => {
  expect(speakerModelNote(null, true)).toBeNull();
  expect(speakerModelNote("ready", true)).toBeNull();
  expect(speakerModelNote("old", true)).toStartWith("A better speaker model is on its way. Until it is here, new meetings use the earlier one");
  expect(speakerModelNote("missing", true)).toContain("new meetings have no speakers");
  expect(speakerModelNote("missing", false)).toBeNull();
});
