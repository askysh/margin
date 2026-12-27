import { useEffect, useState } from "react";
import { ask } from "@tauri-apps/plugin-dialog";
import { api, errorText, on, type ConflictPair, type ConflictSide, type MeetingsChanged } from "../api";
import { whenParts } from "../times";

interface Props {
  /** The conflict copy that is open. */
  path: string;
  notify: (t: string, tone?: "info" | "error") => void;
  /** After a keep: the path of the meeting that stays. */
  onKept: (path: string) => void;
}

function sideLabel(s: ConflictSide): string {
  return [s.name, s.modified ? `changed ${whenParts(s.modified, null).join(" ")}` : ""].filter(Boolean).join(" · ");
}

/** After a keep, the kept meeting opens in place of the copy and loads a moment later. Its
 * title takes the focus, so a keyboard user does not start again at the top of the page. Only
 * while the focus is lost (on the page body), so a click made meanwhile wins. */
function focusTitleWhenShown(tries = 40) {
  const title = document.querySelector<HTMLElement>('[aria-label="Meeting title"]');
  if (title && document.activeElement === document.body) title.focus();
  if (tries > 0) window.setTimeout(() => focusTitleWhenShown(tries - 1), 50);
}

/** A sync conflict copy (D212): compare it with its original and keep one. The other goes to the Trash. */
export function ConflictPanel({ path, notify, onKept }: Props) {
  const [pair, setPair] = useState<ConflictPair | null>(null);
  const [busy, setBusy] = useState(false);

  const compare = async () => {
    try {
      setPair(pair ? null : await api.conflictPair(path));
    } catch (e) {
      notify(errorText(e), "error");
    }
  };

  // An open Compare shows the files as they are now: a sync app or another editor can change
  // either side while it is open (D211 sends the event).
  useEffect(() => {
    if (!pair) return;
    const sides = [pair.original.path, pair.copy.path];
    const sub = on<MeetingsChanged>("meetings-changed", ({ changed, removed }) => {
      if (![...changed, ...removed].some((p) => sides.includes(p))) return;
      api.conflictPair(path).then(setPair).catch(() => setPair(null));
    });
    return () => { sub.then((u) => u()); };
  }, [pair, path]);

  const keep = async (keepCopy: boolean) => {
    const sure = await ask(
      keepCopy
        ? "This copy takes the original's name. The original goes to the Trash. You can restore it from there."
        : "This copy goes to the Trash. You can restore it from there.",
      { title: keepCopy ? "Keep this copy?" : "Keep the original?", kind: "warning", okLabel: "Keep it", cancelLabel: "Cancel" },
    );
    if (!sure) return;
    setBusy(true);
    try {
      const kept = await api.keepConflict(path, keepCopy);
      notify("Kept one version. The other is in the Trash.");
      onKept(kept);
      focusTitleWhenShown();
    } catch (e) {
      notify(errorText(e), "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="callout conflict">
      <p>
        <strong>Conflict copy.</strong> Your sync app kept two versions of this meeting.{" "}
        <button className="link-btn" aria-expanded={!!pair} onClick={compare}>Compare</button>
      </p>
      {pair && (
        <>
          <p>{pair.differs.length ? `Different: ${pair.differs.join(", ")}.` : "The two files are the same."}</p>
          <div className="conflict-sides">
            {[{ s: pair.original, label: "Original" }, { s: pair.copy, label: "This copy" }].map(({ s, label }) => (
              <section key={s.path} className="conflict-side" aria-label={label}>
                <h3 className="eyebrow">{label}</h3>
                <p className="path">{sideLabel(s)}</p>
              </section>
            ))}
            {/* Only what differs, part by part, so the change is not lost in two whole files. */}
            {pair.differs.map((heading, i) =>
              [pair.original, pair.copy].map((s, side) => (
                <section key={`${heading}-${side}`} className="conflict-side" aria-label={`${heading}, ${side ? "this copy" : "original"}`}>
                  <h4 className="conflict-part">{heading}</h4>
                  {s.parts[i]?.text == null
                    ? <p className="path">Not in this file.</p>
                    : <pre className="conflict-text">{s.parts[i].text}</pre>}
                </section>
              )),
            )}
          </div>
          <p>
            <button className="btn btn-quiet" disabled={busy} onClick={() => keep(false)}>Keep the original</button>{" "}
            <button className="btn btn-quiet" disabled={busy} onClick={() => keep(true)}>Keep this copy</button>
          </p>
        </>
      )}
    </div>
  );
}
