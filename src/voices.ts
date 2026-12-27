import type { Voice } from "./api";
import { APP_NAME, DEVICE } from "./platform";

function listed(names: string[]): string {
  return names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

/** The quiet line under the saved voices after an update with a new voice model (D144). Null
 * when all voices are known, and while Margin separates no speakers. */
export function voicesNote(voices: Voice[], separation: boolean): string | null {
  if (!separation) return null;
  const waiting = voices.filter((v) => v.standing === "waits").length;
  if (waiting > 0) {
    const what = waiting === 1 ? "1 saved voice" : `${waiting} saved voices`;
    return `${APP_NAME} makes ${what} again from the audio of your meetings, because this version recognizes voices in a new way. It does this while your ${DEVICE} is plugged in and has no meeting to record or process.`;
  }
  const names = voices.filter((v) => v.standing === "name-again").map((v) => v.name);
  if (names.length === 0) return null;
  return `${APP_NAME} couldn't make the voice of ${listed(names)} again. Name ${names.length === 1 ? "this person" : "each of them"} once more in a new meeting.`;
}

/** What the row of one person says under the name. */
export function voiceHelp(v: Voice): string {
  if (v.standing === "waits") return "Not recognized yet";
  if (v.standing === "name-again") return "Not recognized until you name this person once more";
  return `${v.samples} sample${v.samples === 1 ? "" : "s"}`;
}
