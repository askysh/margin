import { useEffect, useState } from "react";
import { ask } from "@tauri-apps/plugin-dialog";
import { api, errorText, type ClaudeProgram, type ConnectPlan, type ConnectState, type OldEntry } from "../api";
import { rowTime, shortTime } from "../util";

type Notify = (t: string, tone?: "info" | "error") => void;

const NAMES: Record<ClaudeProgram, string> = { code: "Claude Code", desktop: "Claude Desktop" };
/** One line for the settings: a local server has no way to these. */
export const NOT_ON_THE_WEB = "claude.ai on the web and on the phone cannot reach this computer.";

function lastRead(iso: string | null): string {
  if (!iso) return "Claude has read nothing yet.";
  const day = rowTime(iso);
  const time = shortTime(iso);
  return `Last read: ${day === time ? `today ${time}` : `${day} ${time}`}.`;
}

/** Folder settings: give one Claude program this folder, to read. */
export function ConnectClaude({ folder, hasAccount, unsaved, notify }: { folder: string; hasAccount: boolean; unsaved: boolean; notify: Notify }) {
  const [state, setState] = useState<ConnectState | null>(null);
  const [asked, setAsked] = useState<{ program: ClaudeProgram; plan: ConnectPlan } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = () => api.connectState(folder).then(setState).catch((e) => setError(errorText(e)));
  useEffect(() => {
    setAsked(null);
    load();
    // A read that happened while the window was in the back shows when it comes forward.
    window.addEventListener("focus", load);
    return () => window.removeEventListener("focus", load);
  }, [folder, hasAccount]);

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(errorText(e));
    }
    await load();
    setBusy(false);
  };

  const show = (program: ClaudeProgram) => run(async () => setAsked({ program, plan: await api.connectPlan(folder, program) }));
  const connect = (program: ClaudeProgram) =>
    run(async () => {
      await api.connectClaude(folder, program);
      setAsked(null);
    });
  const disconnect = (id: string) =>
    run(async () => {
      const note = await api.disconnectClaude(id);
      if (note) notify(note);
    });

  const programs = (["code", "desktop"] as const).filter((p) => state && (state[p].installed || state[p].link));
  let off: string | null = null;
  if (!hasAccount) off = "Choose a Claude account and save. Then a Claude app can read this folder.";
  else if (unsaved) off = "Save the folder first.";
  else if (state?.store_build) off = "A Claude app cannot start the Microsoft Store version of Margin yet.";
  else if (state && programs.length === 0) off = "Neither Claude Code nor Claude Desktop is installed.";

  return (
    <fieldset className="folder-field connect" disabled={busy}>
      <legend className="field-label">Connect Claude</legend>
      {off ? <p className="folder-help">{off}</p> : (
        <>
          {programs.map((program) => {
            const link = state![program].link;
            if (!link) {
              if (asked?.program === program) return null;
              return <button key={program} type="button" className="btn btn-quiet connect-add" onClick={() => show(program)}>Connect {NAMES[program]}…</button>;
            }
            return (
              <div key={program} className="connect-link">
                <span>
                  <strong>Connected to {NAMES[program]}</strong> ({program === "code" ? link.account : "whoever is signed in there"})
                  <span className="folder-help">{lastRead(link.last_read)}</span>
                  {!link.entry && <span className="folder-help folder-warn" role="alert">The entry is gone from the settings of {NAMES[program]}. Disconnect, then connect again.</span>}
                </span>
                <button type="button" className="link-btn" onClick={() => disconnect(link.id)}>Disconnect</button>
              </div>
            );
          })}
          {asked && !state?.[asked.program].link && (
            <div className="connect-plan" role="group" aria-label={`Connect ${NAMES[asked.program]}`}>
              <ul>{asked.plan.steps.map((step) => <li key={step}>{step}</li>)}</ul>
              {asked.plan.warning && <p className="folder-warn" role="alert">{asked.plan.warning}</p>}
              <div className="row-actions">
                <button type="button" className="btn btn-quiet" onClick={() => setAsked(null)}>Not now</button>
                <button type="button" className="btn btn-primary" onClick={() => connect(asked.program)}>
                  {asked.plan.warning ? "Connect anyway" : "Connect"}
                </button>
              </div>
            </div>
          )}
          <p className="folder-help">{NOT_ON_THE_WEB}</p>
        </>
      )}
      {error && <p className="folder-help folder-warn" role="alert">{error}</p>}
    </fieldset>
  );
}

/** An old `minutes` entry in a Claude config reads past the folders. Say so, and offer to
 * remove it. Nothing is removed without a yes. */
export function OldEntries({ notify, inDialog }: { notify: Notify; inDialog?: boolean }) {
  const [list, setList] = useState<OldEntry[]>([]);
  const load = () => api.oldClaudeEntries().then(setList).catch(() => {});
  useEffect(() => {
    load();
  }, []);
  const remove = async (entry: OldEntry) => {
    const sure = await ask(`Margin removes ${entry.label}. Claude can then not use it any more. Your meetings do not change.`, {
      title: "Remove this entry?", kind: "warning", okLabel: "Remove", cancelLabel: "Cancel",
    });
    if (!sure) return;
    try {
      await api.removeOldClaudeEntry(entry.key);
    } catch (e) {
      notify(errorText(e), "error");
    }
    await load();
  };
  if (list.length === 0) return null;
  return (
    <div className={`old-entries${inDialog ? " in-dialog" : ""}`}>
      {list.map((entry) => (
        <div key={entry.key} className="connect-link" role="alert">
          <span>The old entry {entry.label} can read every meeting, without the folders.</span>
          <button type="button" className="link-btn danger" onClick={() => remove(entry)}>Remove…</button>
        </div>
      ))}
    </div>
  );
}
