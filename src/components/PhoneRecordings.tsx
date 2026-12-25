import { useCallback, useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorText, on, type PhoneInbox } from "../api";
import { existingQuestion } from "../added";
import { tildify } from "../util";
import { APP_NAME, DEVICE, isWindows } from "../platform";
import { Card, Row, SectionHead, ToggleRow } from "./SettingsRows";
import type { SettingsView } from "./Settings";

/** Settings → Phone recordings: a cloud folder that Margin looks into (inbox.rs, D108). */
export function PhoneSection({ notify }: SettingsView) {
  const [box, setBox] = useState<PhoneInbox | null>(null);
  // The folder that waits for the answer about its old recordings, and their number.
  const [asking, setAsking] = useState<{ folder: string; count: number } | null>(null);

  const refresh = useCallback(() => api.phoneInbox().then(setBox).catch(() => {}), []);
  useEffect(() => {
    refresh();
    const sub = on<PhoneInbox>("phone-inbox", setBox);
    return () => { sub.then((stop) => stop()); };
  }, [refresh]);

  const turnOn = async (folder: string, addExisting: boolean | null) => {
    try {
      const answer = await api.phoneInboxOn(folder, addExisting);
      setBox(answer.status);
      setAsking(answer.question === null ? null : { folder, count: answer.question });
    } catch (e) {
      setAsking(null);
      notify(errorText(e), "error");
    }
  };
  const chooseFolder = async () => {
    const picked = await open({ directory: true, multiple: false, title: "Choose the folder for phone recordings", defaultPath: box?.folder ?? undefined });
    if (typeof picked === "string") await turnOn(picked, null);
  };
  const toggle = async (on: boolean) => {
    if (!on) {
      setAsking(null);
      api.phoneInboxOff().then(setBox).catch((e) => notify(errorText(e), "error"));
    } else if (box?.folder && !box.paused) await turnOn(box.folder, null);
    else await chooseFolder();
  };

  if (!box) return null;
  const question = asking && existingQuestion(asking.count);
  return (
    <>
      <SectionHead title="Phone recordings" about={`Record on your phone, save to a cloud folder, and find it in ${APP_NAME}.`} />
      <Card note={cloudNote(box)}>
        <ToggleRow
          title="Add recordings from a folder"
          help={`While ${APP_NAME} runs, each new recording in the folder is added once. The file stays in the folder. ${APP_NAME} does not look into the folders inside it.`}
          checked={box.on}
          onChange={toggle}
        />
        {box.folder && (
          <Row title="Folder" help={<span className="path">{tildify(box.folder)}</span>}>
            <button className="btn btn-quiet" onClick={chooseFolder}>Change…</button>
          </Row>
        )}
        {asking && question && (
          <div className="set-row set-row-stacked" role="alertdialog" aria-label="Recordings in this folder">
            <span className="set-row-text"><span className="set-row-title">{question.text}</span><span className="set-help path">{tildify(asking.folder)}</span></span>
            <div className="row-actions">
              <button className="btn btn-primary" autoFocus onClick={() => turnOn(asking.folder, false)}>{question.skip}</button>
              <button className="btn btn-quiet" onClick={() => turnOn(asking.folder, true)}>{question.add}</button>
              <button className="btn btn-quiet" onClick={() => setAsking(null)}>Cancel</button>
            </div>
          </div>
        )}
        {box.paused && <Row title="Not working now" help={box.paused} />}
        {box.waiting > 0 && <Row title={box.waiting === 1 ? "1 recording is on its way" : `${box.waiting} recordings are on their way`} help={`${APP_NAME} adds a file when it is complete.`} />}
      </Card>
      {box.problems.length > 0 && (
        <Card title="Not added">
          {box.problems.map((p) => <Row key={p.name} title={p.name} help={`This file ${p.reason}`} />)}
        </Card>
      )}
      <SetupSteps />
    </>
  );
}

function cloudNote(box: PhoneInbox): string {
  const service = box.cloud ?? "the cloud service that you choose";
  return `Your recordings pass through ${service}, under your account and its terms. ${APP_NAME} transcribes them on this ${DEVICE}.`;
}

/** The steps on the phone. Each one is from the help pages of Apple and Google (D108). */
function SetupSteps() {
  return (
    <>
      <Card title="On this computer">
        <ol className="phone-steps">
          <li>Install the app of your cloud service{isWindows ? ", such as iCloud for Windows or Google Drive for desktop" : ". iCloud Drive is part of macOS"}.</li>
          <li>Make a folder in it, for example “Margin”, and choose that folder above.</li>
        </ol>
      </Card>
      <Card title="On an iPhone">
        <ol className="phone-steps">
          <li>In Voice Memos, tap the recording, tap the More button, then tap Share.</li>
          <li>Scroll down and tap Save to Files.</li>
          <li>Go to your folder, then tap Save.</li>
        </ol>
      </Card>
      <Card title="On an Android phone" note="Many recorder apps can also share a recording to Drive. The names of the steps differ between phones.">
        <ol className="phone-steps">
          <li>Record with the recorder app. Choose M4A, MP3, AAC, WAV or Opus if it asks for a file type.</li>
          <li>In the Google Drive app, tap New, then Upload, and tap the recording.</li>
          <li>If the file lands in My Drive, move it to your folder.</li>
        </ol>
      </Card>
    </>
  );
}
