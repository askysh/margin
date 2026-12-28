import type { LoadedNotes, MeetingDetail } from "./api";

/** The characters that Rust's `str::trim` removes (the Unicode White_Space property). The
 * JavaScript `trim` differs: it removes U+FEFF and keeps U+0085. */
const RUST_SPACE = "\\t\\n\\v\\f\\r \\u0085\\u00a0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000";
const RUST_TRIM = new RegExp(`^[${RUST_SPACE}]+|[${RUST_SPACE}]+$`, "g");

/** The notes as the meeting file stores them. `library::splice_notes` trims the text (as
 * Rust does), cuts it into lines (a line ends at `\n`, and a `\r` before it goes), and turns
 * a `## ` line into `### `, so a level-2 heading can't end the Notes section. It does this
 * inside code fences too. A fence in the notes changes nothing else. Keep the two in step. */
export function storedNotes(notes: string): string {
  return notes
    .replace(RUST_TRIM, "")
    .split("\n")
    .map((l) => l.replace(/\r$/, ""))
    .map((l) => (l.startsWith("## ") ? `### ${l.slice(3)}` : l))
    .join("\n");
}

/** True when `disk` is what saving `local` writes. Then the editor keeps `local`, with the
 * caret where it is, and does not take the stored copy. */
export function sameNotes(local: string, disk: string): boolean {
  return local === disk || storedNotes(local) === disk;
}

/** What a save compares the file with, after the view read `disk`. With unsaved edits the
 * editor does not show the notes of `disk`, so a change in them must still raise the question.
 * With `typed_on`, the notes of `disk` are the draft, and not what the file has. */
export function loadedNotes(before: LoadedNotes, disk: Pick<MeetingDetail, "notes" | "revision" | "typed_on">, unsaved: boolean): LoadedNotes {
  if (disk.typed_on) return disk.typed_on;
  return { notes: unsaved ? before.notes : disk.notes, revision: disk.revision };
}
