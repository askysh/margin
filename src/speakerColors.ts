// Which quiet colour a speaker has in the chips and in the transcript (DECISIONS.md D112).
// The colour is only a second sign: the name is always there too. Pure, so `bun test`
// covers it.
import type { MeetingDetail } from "./api";

/** After the sixth voice the colours repeat. tokens.css has `--speaker-1` to `--speaker-6`. */
export const SPEAKER_COLORS = 6;

/** The class of each label of the file: "tone-you", "tone-unsure" or "tone-1" to "tone-6".
 * The backend gives each person the place of their voice in the file (people.rs), so a
 * name or a join does not move the colour of anyone else. */
export function speakerTones(m: MeetingDetail): Map<string, string> {
  return new Map(
    m.speakers.flatMap((s) => {
      const tone = s.you ? "you" : s.place === null ? "unsure" : String((s.place % SPEAKER_COLORS) + 1);
      return s.labels.map((label) => [label, `tone-${tone}`] as const);
    }),
  );
}
