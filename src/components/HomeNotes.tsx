import { useCallback, useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import type { FirstCopy } from "../added";
import { api, errorText, type HomeNotes as Notes, type Settings } from "../api";
import { APP_NAME, SHOW_IN_FILES } from "../platform";
import { copyText, tildify } from "../util";
import { useFolders } from "./Folders";

type Notify = (t: string, tone?: "info" | "error") => void;

/** What needs the person, read when the page shows, when the window gets the focus, and when
 * `key` changes. */
export function useHomeNotes(key: string) {
  const [notes, setNotes] = useState<Notes | null>(null);
  const read = useCallback(() => api.homeNotes().then(setNotes).catch(() => {}), []);
  useEffect(() => { read(); }, [read, key]);
  useEffect(() => {
    window.addEventListener("focus", read);
    return () => window.removeEventListener("focus", read);
  }, [read]);
  return { notes, read };
}

/** Choose the meetings folder and save it. Answers with the new settings, or null. */
async function chooseFolder(settings: Settings): Promise<Settings | null> {
  const chosen = await open({ directory: true, multiple: false, title: "Choose the meetings folder" });
  if (typeof chosen !== "string") return null;
  // These are saved in other files, and only when they change.
  const { vocabulary, summary_instructions, open_at_login, ...rest } = settings;
  return api.saveSettings({ ...rest, output_dir: chosen });
}

/** The top of the start page: a meetings folder that is gone, audio that is no meeting yet,
 * Claude accounts to choose again, and the notes of an interrupted recording (D134). */
export function HomeNotes({ notes, read, settings, onSettings, onMade, notify, busy }: {
  notes: Notes;
  read: () => void;
  settings: Settings;
  onSettings: (s: Settings) => void;
  /** A meeting is being made from kept audio. */
  onMade: (copy: FirstCopy) => void;
  notify: Notify;
  busy: boolean;
}) {
  const { editFolder } = useFolders();
  const [working, setWorking] = useState(false);
  const run = async (work: () => Promise<unknown>) => {
    setWorking(true);
    try {
      await work();
    } catch (e) {
      notify(errorText(e), "error");
    } finally {
      setWorking(false);
      read();
    }
  };
  const choose = () => run(async () => {
    const saved = await chooseFolder(settings);
    if (saved) onSettings(saved);
  });
  const { folder_gone: gone, folder_made: made, audio, accounts, draft } = notes;

  return (
    <>
      {gone && (
        <div className="callout callout-error" role="alert">
          <p><strong>Your meetings folder is not there.</strong> {APP_NAME} looks for it at <span className="path">{tildify(gone)}</span>. Connect its disk, or choose the folder if it moved. {APP_NAME} makes no new folder until you record.</p>
          <div className="row-actions">
            <button className="btn btn-primary" onClick={choose} disabled={working || busy}>Choose the folder…</button>
          </div>
        </div>
      )}
      {made && (
        <div className="callout">
          <p><strong>Your meetings folder was not there, so {APP_NAME} made a new one for your recording.</strong> The recording is in <span className="path">{tildify(made)}</span>. Your older meetings are not in it. If the folder moved, choose it.</p>
          <div className="row-actions">
            <button className="btn btn-quiet" onClick={choose} disabled={working || busy}>Choose the folder…</button>
            <button className="btn btn-quiet" onClick={() => run(() => api.dismissHomeNote(null))} disabled={working}>Dismiss</button>
          </div>
        </div>
      )}
      {audio.map(({ path, dismiss }) => (
        <div className="callout" key={path}>
          <p><strong>There is a recording with no meeting.</strong> {APP_NAME} could not finish it. The audio is safe in <span className="path">{tildify(path)}</span>.</p>
          <div className="row-actions">
            <button className="btn btn-primary" disabled={working || busy || !!gone} onClick={() => run(async () => onMade(await api.keptAudioToMeeting(path)))}>Make a meeting</button>
            <button className="btn btn-quiet" onClick={() => api.reveal(path).catch((e) => notify(errorText(e), "error"))}>{SHOW_IN_FILES}</button>
            {dismiss && <button className="btn btn-quiet" onClick={() => run(() => api.dismissHomeNote(path))} disabled={working} title="The audio file stays">Dismiss</button>}
          </div>
        </div>
      ))}
      {accounts.length > 0 && (
        <div className="callout">
          <p><strong>Choose the Claude accounts again.</strong> The meetings folder changed, and an account counts only for the place where you chose it. Until then, {APP_NAME} sends nothing to Claude from {accounts.length === 1 ? "this folder" : "these folders"}.</p>
          <div className="row-actions home-accounts">
            {accounts.map(({ id, name }) => <button key={id} className="btn btn-quiet" onClick={() => editFolder(id)}>{name}…</button>)}
          </div>
        </div>
      )}
      {draft && (
        <div className="callout">
          <p><strong>Notes from an interrupted recording.</strong> {APP_NAME} closed before the meeting was saved. Here's what you typed:</p>
          <pre className="notes notes-static">{draft}</pre>
          <div className="row-actions">
            <button className="btn btn-quiet" onClick={() => copyText(draft)}>Copy</button>
            <button className="btn btn-quiet" onClick={() => run(api.discardOrphanedDraft)} disabled={working}>Discard</button>
          </div>
        </div>
      )}
    </>
  );
}
