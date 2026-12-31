import { useEffect, useState } from "react";
import { api, errorText, type ResetPreview } from "../api";
import { bytes, tildify } from "../util";
import { APP_NAME, isWindows } from "../platform";

type Notify = (t: string, tone?: "info" | "error") => void;

/** Settings → General → Start over. Keeps meetings, models and voices unless you untick them. */
export function ResetDialog({ onCancel, onDone, onBusy, notify }: { onCancel: () => void; onDone: () => void; onBusy: (busy: boolean) => void; notify: Notify }) {
  const [preview, setPreview] = useState<ResetPreview | null>(null);
  const [deleteMeetings, setDeleteMeetings] = useState(false);
  const [deleteModels, setDeleteModels] = useState(false);
  const [forgetVoices, setForgetVoices] = useState(false);
  const [confirm, setConfirm] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => { api.resetPreview().then(setPreview).catch((e) => notify(errorText(e), "error")); }, [notify]);

  const needsTyping = deleteMeetings && (preview?.meeting_count ?? 0) > 0;
  const canReset = !busy && (!needsTyping || confirm.trim().toLowerCase() === "delete");

  const run = async () => {
    setBusy(true);
    onBusy(true);
    try {
      const r = await api.reset({ delete_meetings: deleteMeetings, delete_models: deleteModels, forget_voices: forgetVoices });
      forgetViewPrefs();
      notify(r.meetings_trashed ? `${APP_NAME} was reset. ${r.meetings_trashed} meetings moved to the Trash.` : `${APP_NAME} was reset. Your meetings are untouched.`);
      // The reset is done, but the Keychain kept something. This says what to do.
      if (r.calendars_left) notify(r.calendars_left, "error");
      onDone();
    } catch (e) {
      notify(errorText(e), "error");
      setBusy(false);
      onBusy(false);
    }
  };

  return (
    <div className="dialog-backdrop" onKeyDown={(e) => {
      if (e.key === "Tab") return keepFocusIn(e);
      if (e.key !== "Escape" || busy) return;
      e.preventDefault(); // so Settings, under the dialog, stays open
      onCancel();
    }}>
      <div className="dialog" role="alertdialog" aria-modal="true" aria-labelledby="reset-title">
        <h1 id="reset-title">Reset {APP_NAME}?</h1>
        <p>Your settings are cleared and setup runs again.{isWindows ? "" : " macOS keeps the permissions you already gave."}</p>
        <ul className="reset-list">
          <li className="reset-always">Settings, the processing queue and logs are cleared.</li>
          {(preview?.folder_count ?? 0) > 0 && (
            <li className="reset-always">{deleteMeetings ? "Your folders go, with their Claude accounts and rules." : "Your folders stay, but they lose their Claude accounts and rules. You choose them again."}</li>
          )}
          {!deleteMeetings && <li className="reset-always">Recordings with no meeting yet move to <span className="path">failed-captures</span> in your meetings folder, each with its title and notes.</li>}
          <li>
            <label className="check">
              <input type="checkbox" checked={!deleteMeetings} onChange={(e) => setDeleteMeetings(!e.target.checked)} />
              <span>Keep my meetings <span className="quiet">({preview?.meeting_count ?? "…"} in {preview ? tildify(preview.output_dir) : "…"})</span></span>
            </label>
          </li>
          <li>
            <label className="check">
              <input type="checkbox" checked={!deleteModels} onChange={(e) => setDeleteModels(!e.target.checked)} />
              <span>Keep downloaded speech models <span className="quiet">({preview ? bytes(preview.models_bytes) : "…"}, saves re-downloading)</span></span>
            </label>
          </li>
          <li>
            <label className="check">
              <input type="checkbox" checked={!forgetVoices} onChange={(e) => setForgetVoices(!e.target.checked)} />
              <span>Keep recognized voices <span className="quiet">({preview?.voice_count ?? "…"}{preview?.upstream_app_installed ? ", shared with the Minutes app" : ""})</span></span>
            </label>
          </li>
        </ul>
        {needsTyping && (
          <div className="danger-confirm">
            <p><strong>{preview?.meeting_count} meetings and their audio will be moved to the Trash.</strong> You can restore them from the Trash until you empty it. Type <span className="mono">delete</span> to confirm.</p>
            <input className="field" value={confirm} onChange={(e) => setConfirm(e.target.value)} placeholder="delete" autoFocus />
          </div>
        )}
        <div className="dialog-actions">
          <button className="btn btn-quiet" onClick={onCancel} disabled={busy} autoFocus={!needsTyping}>Cancel</button>
          <button className="btn btn-danger" onClick={run} disabled={!canReset}>{busy ? "Resetting…" : `Reset ${APP_NAME}`}</button>
        </div>
      </div>
    </div>
  );
}

/** What the window keeps itself: the speed of the player and the hidden sidebar. */
function forgetViewPrefs() {
  try {
    Object.keys(window.localStorage).filter((key) => key.startsWith("margin.")).forEach((key) => window.localStorage.removeItem(key));
  } catch {
    // A view preference is no private data.
  }
}

/** aria-modal promises that focus stays in the dialog: Tab from the last control goes to
 * the first, and Shift-Tab from the first to the last. */
export function keepFocusIn(e: React.KeyboardEvent<HTMLElement>) {
  const dialog = e.currentTarget.querySelector<HTMLElement>(".dialog");
  if (!dialog) return;
  const controls = [...dialog.querySelectorAll<HTMLElement>("button, input, select, textarea, [tabindex]:not([tabindex='-1'])")].filter(
    (el) => !(el as HTMLButtonElement).disabled && el.offsetParent !== null,
  );
  if (controls.length === 0) return;
  const first = controls[0];
  const last = controls[controls.length - 1];
  const at = document.activeElement;
  if (e.shiftKey && (at === first || !dialog.contains(at))) {
    e.preventDefault();
    last.focus();
  } else if (!e.shiftKey && (at === last || !dialog.contains(at))) {
    e.preventDefault();
    first.focus();
  }
}
