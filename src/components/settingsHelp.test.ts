import { expect, test } from "bun:test";
import { SPEAKER_MODEL_HELP, commandHelp, wikiHelp } from "./SettingsSections";

test("with folders, Settings says that the wiki and the command do not run", () => {
  for (const text of [wikiHelp(true, true), wikiHelp(false, true), commandHelp(true)]) expect(text).toStartWith("Off now, because you have folders");
  expect(wikiHelp(true, false)).not.toContain("Off now");
  expect(commandHelp(false)).toContain("It does not run while you have folders");
});

test("the speaker model row warns about saved voices and the 15-minute limit", () => {
  expect(SPEAKER_MODEL_HELP).toContain("the voices you saved are not recognized");
  expect(SPEAKER_MODEL_HELP).toContain("limit of 15 minutes");
});
