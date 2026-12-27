import type { SpeakerModel } from "./api";
import { APP_NAME } from "./platform";

/** What Settings says under "Tell speakers apart" while the new speaker model is on its way
 * (D149). Null when it is in use, and while Margin separates no speakers. */
export function speakerModelNote(state: SpeakerModel | null, separation: boolean): string | null {
  if (!separation || state === null || state === "ready") return null;
  const next = `${APP_NAME} downloads it when you are online, and changes to it when no meeting is recorded or processed.`;
  if (state === "old") return `A better speaker model is on its way. Until it is here, new meetings use the earlier one, and no voice is saved. ${next}`;
  return `The speaker model is not here yet. Until it is, new meetings have no speakers. ${next}`;
}
