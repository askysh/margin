import { useEffect, useRef, useState } from "react";
import { save } from "@tauri-apps/plugin-dialog";
import { api, errorText, type Job } from "../api";
import { jobTitle } from "../added";
import { copyText } from "../util";
import { keepFocusIn } from "./ResetDialog";
import { APP_NAME, DEVICE } from "../platform";

interface Pick {
  id: string;
  title: string;
  /** The day, to tell two meetings with one title apart. */
  day: string;
}

/** Where a report goes. report.rs has the same address, and a test there compares them. */
const MAIL = "mail@akashmishra.com";

const day = (iso: string) => new Date(iso).toLocaleDateString(undefined, { day: "numeric", month: "short" });

/** "Report a problem" (D153): what happened in the user's words, and the exact text that goes with
 * it. The titles and the days in the list are for the user only and never go into the text. The user
 * sends it by email, as an issue or as a file. The app sends nothing. */
export function ReportProblem({ meeting, onClose, notify }: {
  /** The meeting that the user came from. It is picked, and the user can take it out. */
  meeting: { jobId: string; title: string } | null;
  onClose: () => void;
  notify: (t: string, tone?: "info" | "error") => void;
}) {
  const [about, setAbout] = useState("");
  const [meetings, setMeetings] = useState<Pick[]>(meeting ? [{ id: meeting.jobId, title: meeting.title, day: "" }] : []);
  const [picked, setPicked] = useState<string[]>(meeting ? [meeting.jobId] : []);
  const [text, setText] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const box = useRef<HTMLTextAreaElement>(null);
  // The focus goes back where it was when the box closes.
  const opener = useRef(document.activeElement);

  useEffect(() => {
    let live = true;
    box.current?.focus();
    api.listJobs().then((jobs: Job[]) => {
      if (!live) return;
      const all = jobs.map((j) => ({ id: j.id, title: jobTitle(j), day: day(j.created_at) }));
      // An older meeting is not in the list of the newest jobs.
      setMeetings((first) => [...first.filter((f) => !all.some((j) => j.id === f.id)), ...all]);
    }).catch(() => {});
    return () => {
      live = false;
      if (opener.current instanceof HTMLElement) opener.current.focus();
    };
  }, []);

  useEffect(() => {
    let live = true;
    // No button works until the text fits the meetings that are picked.
    setText(null);
    api.reportText(picked).then((t) => live && setText(t), (e) => live && notify(errorText(e), "error"));
    return () => { live = false; };
  }, [picked]);

  const pick = (id: string, on: boolean) => setPicked((now) => meetings.map((m) => m.id).filter((m) => (m === id ? on : now.includes(m))));

  const whole = () => [about.trim(), text].filter(Boolean).join("\n\n");
  const copy = async () => {
    const copied = await copyText(whole());
    notify(copied ? "Report copied." : "Couldn't copy to the clipboard.", copied ? "info" : "error");
  };
  const run = async (work: (text: string) => Promise<boolean>) => {
    if (!text || busy) return;
    setBusy(true);
    try {
      if (await work(text)) onClose();
    } catch (e) {
      notify(errorText(e), "error");
    } finally {
      setBusy(false);
    }
  };
  const saveFile = () => run(async (t) => {
    const path = await save({ title: "Save the report", defaultPath: `${APP_NAME} report.txt`, filters: [{ name: "Text", extensions: ["txt"] }] });
    if (!path) return false;
    const file = await api.saveReport(path, about, t);
    notify(`Report saved. Attach the file to a message to ${MAIL}.`);
    api.reveal(file).catch(() => {});
    return true;
  });
  const send = (way: "email" | "issue") => run(async (t) => {
    // The report is on the clipboard first, for a text that is too long and for a computer with
    // no mail program.
    const copied = await copyText(way === "issue" ? t : whole());
    const { whole: all } = await api.sendReport(way, about, t);
    const paste = way === "email" ? `Paste it into the email, or into a message to ${MAIL}.` : "Paste it into the issue.";
    if (!all) notify(`The report was too long to fill in. ${copied ? `It is copied. ${paste}` : "Save it as a file."}`, copied ? "info" : "error");
    // Windows asks for a program when it has none for mail, and says nothing to Margin.
    else if (way === "email" && copied) notify(`If no email opens, paste the report into a message to ${MAIL}. It is copied.`);
    return all || copied;
  });

  return (
    <div
      className="dialog-backdrop"
      onKeyDown={(e) => {
        if (e.key === "Tab") return keepFocusIn(e);
        if (e.key !== "Escape" || busy) return;
        e.preventDefault();
        onClose();
      }}
    >
      <div className="dialog words-dialog report-dialog" role="dialog" aria-modal="true" aria-labelledby="report-title">
        <h1 id="report-title">Report a problem</h1>
        <p>Say what happened. Then send it by email or as an issue on GitHub, which everybody can read, or save it as a file and send that to <span className="report-mail">{MAIL}</span>. {APP_NAME} sends nothing by itself.</p>
        <label className="field-label" htmlFor="report-about">What happened</label>
        <textarea id="report-about" ref={box} className="field" rows={4} value={about} onChange={(e) => setAbout(e.target.value)} placeholder="What you did, what you expected, and what happened instead. Leave out names." />
        {meetings.length > 0 && (
          <>
            <span className="field-label" id="report-meetings">Is it about a meeting?</span>
            <div className="report-meetings" role="group" aria-labelledby="report-meetings">
              {meetings.map((m) => (
                <label key={m.id}>
                  <input type="checkbox" checked={picked.includes(m.id)} onChange={(e) => pick(m.id, e.target.checked)} />
                  <span className="report-title">{m.title}</span>
                  <span className="mono">{m.day}</span>
                </label>
              ))}
            </div>
          </>
        )}
        <label className="field-label" htmlFor="report-text">Goes with it</label>
        <textarea id="report-text" className="field mono" rows={8} readOnly value={text ?? "One moment…"} spellCheck={false} aria-describedby="report-help" />
        <p className="folder-help" id="report-help">Technical facts about this {DEVICE}, the settings, and the meetings that you pick. No titles, no names, no dates and no words of a meeting.</p>
        <div className="dialog-actions">
          <button type="button" className="btn btn-quiet" onClick={onClose} disabled={busy}>Cancel</button>
          <button type="button" className="btn btn-quiet" onClick={copy} disabled={!text || busy}>Copy</button>
          <button type="button" className="btn btn-quiet" onClick={() => send("issue")} disabled={!text || busy}>GitHub issue</button>
          <button type="button" className="btn btn-quiet" onClick={saveFile} disabled={!text || busy}>Save as a file</button>
          <button type="button" className="btn btn-primary" onClick={() => send("email")} disabled={!text || busy}>Write an email</button>
        </div>
      </div>
    </div>
  );
}
