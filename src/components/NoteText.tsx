import { useState } from "react";
import { noteParagraphs } from "../added";
import { tsSeconds } from "../meetingMarkdown";
import type { MeetingDetail } from "../api";
import { Markdown } from "./Markdown";

/** The body of a Note: the words, with no speakers and no times. The summary of a text
 * this short stays closed, because the text says it all. */
export function NoteText({ note, sections }: { note: MeetingDetail; sections: { heading: string; body: string }[] }) {
  const [open, setOpen] = useState(false);
  const text = noteParagraphs(note.transcript, tsSeconds);
  return (
    <>
      <section className="note-text" aria-label="Text">
        {text.map((p, i) => <p key={i}>{p}</p>)}
      </section>
      {sections.length > 0 && (
        <button className="btn btn-quiet btn-sm note-more" aria-expanded={open} onClick={() => setOpen((o) => !o)}>{open ? "Hide summary" : "Show summary"}</button>
      )}
      {open && sections.map((s) => (
        <section key={s.heading} className="summary-block">
          <h2 className="eyebrow">{s.heading}</h2>
          <Markdown source={s.body} />
        </section>
      ))}
    </>
  );
}
