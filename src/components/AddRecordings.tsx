import { useCallback, useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorText, on } from "../api";
import { addReport, AUDIO_TYPES, reportTitle, type AddReport, type FirstCopy } from "../added";
import { APP_NAME } from "../platform";

type Notify = (t: string, tone?: "info" | "error") => void;

interface Options {
  /** False during setup and Reset, and while Margin has no page to show a result on. */
  enabled: boolean;
  notify: Notify;
  /** Show the processing view of a job that was added. */
  onFollow: (jobId: string) => void;
}

/** Everything about adding audio files: the file dialog, the drop, and what happened. */
export function useAddRecordings({ enabled, notify, onFollow }: Options) {
  const [dropping, setDropping] = useState(false);
  const [adding, setAdding] = useState(0);
  const [report, setReport] = useState<AddReport | null>(null);
  const latest = useRef({ enabled, notify, onFollow });
  latest.current = { enabled, notify, onFollow };

  const add = useCallback(async (paths: string[]) => {
    if (!paths.length || !latest.current.enabled) return;
    setReport(null);
    setAdding((n) => n + paths.length);
    try {
      const r = addReport(await api.addRecordings(paths));
      if (r.lines.length) setReport(r);
      if (r.toast) latest.current.notify(r.toast);
      if (r.follow) latest.current.onFollow(r.follow);
    } catch (e) {
      latest.current.notify(errorText(e), "error");
    } finally {
      setAdding((n) => n - paths.length);
    }
  }, []);

  const choose = useCallback(async () => {
    if (!latest.current.enabled) return;
    const picked = await open({ multiple: true, title: "Add a recording", filters: [{ name: "Audio", extensions: AUDIO_TYPES }] });
    add(typeof picked === "string" ? [picked] : (picked ?? []));
  }, [add]);

  useEffect(() => {
    // Tauri gives the paths of dropped files. The page itself never gets them.
    const subs = [
      on<{ paths: string[] }>("tauri://drag-enter", (e) => latest.current.enabled && e.paths.length > 0 && setDropping(true)),
      on("tauri://drag-leave", () => setDropping(false)),
      on<{ paths: string[] }>("tauri://drag-drop", (e) => {
        setDropping(false);
        add(e.paths);
      }),
      on("add-recording", choose),
    ];
    return () => subs.forEach((s) => s.then((stop) => stop()));
  }, [add, choose]);

  return { choose, dropping, adding, report, dismiss: () => setReport(null) };
}

/** Covers the window while files are over it. */
export function DropHint() {
  return (
    <div className="drop-hint" aria-hidden>
      <div className="drop-hint-card">
        <strong>Drop to add the recording</strong>
        <span>{APP_NAME} copies the file. The original stays where it is.</span>
      </div>
    </div>
  );
}

/** A quiet line while Margin copies the files. A large file, or one that a cloud service
 * still has to download, can take a while. */
export function AddingNote({ count }: { count: number }) {
  return (
    <div className="toast adding-note" role="status">
      <span className="spinner" aria-hidden /> {count === 1 ? "Adding the recording…" : `Adding ${count} recordings…`}
    </div>
  );
}

/** The files that were not added, or not in full, and why. It stays until the user closes it. */
export function AddReportDialog({ report, onOpen, onClose }: { report: AddReport; onOpen: (first: FirstCopy) => void; onClose: () => void }) {
  const close = useRef<HTMLButtonElement>(null);
  useEffect(() => close.current?.focus(), []);
  return (
    <div className="dialog-backdrop" onKeyDown={(e) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      onClose();
    }}>
      <div className="dialog" role="alertdialog" aria-modal="true" aria-labelledby="add-report-title">
        <h1 id="add-report-title">{reportTitle(report)}</h1>
        <ul className="add-report">
          {report.lines.map((line, i) => (
            <li key={i}>
              {line.text}{" "}
              {line.open && <button className="link-btn" onClick={() => onOpen(line.open!)}>Open it</button>}
            </li>
          ))}
        </ul>
        <div className="dialog-actions">
          <button ref={close} className="btn btn-primary" onClick={onClose}>OK</button>
        </div>
      </div>
    </div>
  );
}
