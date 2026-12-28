import { useEffect, useState } from "react";
import { api, errorText } from "../api";
import { APP_NAME } from "../platform";

/** The lines that the clean-up took out of this transcript, with a way back for each (D226).
 * Nothing shows for a meeting that lost no line. */
export function RemovedLines({ path, version, locked, notify, onBack }: {
  path: string;
  /** Changes when the meeting file changed, so the list is read again. */
  version: unknown;
  /** The file is being written: a job or a summary runs. */
  locked: boolean;
  notify: (t: string, tone?: "info" | "error") => void;
  onBack: () => void;
}) {
  const [lines, setLines] = useState<string[]>([]);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let live = true;
    api.removedLines(path).then((l) => live && setLines(l)).catch(() => live && setLines([]));
    return () => { live = false; };
  }, [path, version]);
  if (lines.length === 0) return null;

  const putBack = async (some: string[]) => {
    setBusy(true);
    try {
      await api.putLinesBack(path, some);
      setLines(await api.removedLines(path));
      notify(some.length === 1 ? "The line is in the transcript again." : "The lines are in the transcript again.");
      onBack();
    } catch (e) {
      notify(errorText(e), "error");
    } finally {
      setBusy(false);
    }
  };
  return <RemovedList lines={lines} open={open} busy={busy || locked} onToggle={() => setOpen((o) => !o)} onPutBack={putBack} />;
}

export function RemovedList({ lines, open, busy, onToggle, onPutBack }: { lines: string[]; open: boolean; busy: boolean; onToggle: () => void; onPutBack: (lines: string[]) => void }) {
  return (
    <section className="removed-lines">
      <p className="quiet-note">
        {APP_NAME} took {lines.length === 1 ? "1 line" : `${lines.length} lines`} out of the transcript, because the speech model often writes such lines when nobody speaks.{" "}
        <button className="link-btn" aria-expanded={open} onClick={onToggle}>{open ? "Hide" : "Show"}</button>
        {open && lines.length > 1 && <>{" "}<button className="link-btn" disabled={busy} onClick={() => onPutBack(lines)}>Put all back</button></>}
      </p>
      {open && (
        <ul>
          {lines.map((line, i) => (
            <li key={`${i}-${line}`}>
              <span>{line}</span>
              <button className="link-btn" disabled={busy} aria-label={`Put back: ${line}`} onClick={() => onPutBack([line])}>Put back</button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
