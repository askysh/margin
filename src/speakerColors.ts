// Which quiet colour a speaker has in the chips and in the transcript (DECISIONS.md D112).
// The colour is only a second sign: the name is always there too. Pure, so `bun test`
// covers it.
import type { MeetingDetail, Speaker } from "./api";

/** After the sixth person the colours repeat. tokens.css has `--speaker-1` to `--speaker-6`. */
export const SPEAKER_COLORS = 6;

/** The class of each label of the file: "tone-you", "tone-unsure" or "tone-1" to "tone-6".
 * The numbers follow the first line of each person, so a rename does not move a colour. */
export function speakerTones(m: MeetingDetail): Map<string, string> {
  const person = new Map<string, Speaker>(m.speakers.flatMap((s) => s.labels.map((label) => [label, s] as const)));
  const tones = new Map<string, string>();
  let next = 0;
  for (const turn of m.transcript) {
    const s = turn.speaker ? person.get(turn.speaker) : undefined;
    if (!s || tones.has(s.label)) continue;
    // Unsure lines also take a place, so their colour is free when the user names them.
    const color = s.you ? "you" : String((next++ % SPEAKER_COLORS) + 1);
    for (const label of s.labels) tones.set(label, `tone-${s.unsure ? "unsure" : color}`);
  }
  return tones;
}
