import { useState } from "react";
import { ask } from "@tauri-apps/plugin-dialog";
import { api, errorText } from "../api";
import { Logo } from "./Logo";
import { MicIcon, PermissionRow, SpeakerIcon } from "./PermissionRow";
import { Card, Row, SectionHead, ToggleRow } from "./SettingsRows";
import { restart, useUpdateStatus } from "./Updates";
import { NOT_ON_THE_WEB, OldEntries } from "./ConnectClaude";
import { useFolders } from "./Folders";
import { ReportProblem } from "./ReportProblem";
import type { SettingsView } from "./Settings";
import { APP_NAME, DEVICE, hasSystemAudioPermission, OS_NAME } from "../platform";
import { voiceHelp, voicesNote } from "../voices";

export function VoicesSection({ s, voices, setVoices, notify }: SettingsView) {
  const forget = async (slug: string, name: string) => {
    const sure = await ask(`${APP_NAME} stops labelling ${name} by voice in new meetings. Meetings that already name ${name} stay as they are.`, {
      title: `Forget ${name}'s voice?`,
      kind: "warning",
      okLabel: "Forget",
      cancelLabel: "Cancel",
    });
    if (!sure) return;
    try {
      await api.forgetVoice(slug);
      notify(`${APP_NAME} forgot ${name}'s voice.`);
    } catch (e) {
      notify(`Couldn't forget ${name}'s voice: ${errorText(e)}`, "error");
    }
    setVoices(await api.listVoices().catch(() => voices));
  };
  return (
    <>
      <SectionHead title="Voices" about={`People ${APP_NAME} recognizes by voice and labels by name in new meetings.`} />
      {voices.length === 0 ? (
        <Card>
          <p className="set-empty">
            <strong>No voices yet.</strong> Rename a speaker in a meeting and keep “Recognize this voice” checked.
            {APP_NAME} then labels that person in later meetings.
          </p>
        </Card>
      ) : (
        <Card title={`Voices ${APP_NAME} recognizes`} note={voicesNote(voices, s.speaker_separation !== false)}>
          <ul className="set-list" aria-label={`Voices ${APP_NAME} recognizes`}>
            {voices.map((v) => (
              <li key={v.slug}>
                <Row title={v.name} help={voiceHelp(v)}>
                  <button className="btn btn-quiet btn-danger-quiet" aria-label={`Forget ${v.name}`} onClick={() => forget(v.slug, v.name)}>Forget</button>
                </Row>
              </li>
            ))}
          </ul>
        </Card>
      )}
    </>
  );
}

export function PermissionsSection({ perms, refreshPerms }: SettingsView) {
  return (
    <>
      <SectionHead title="Permissions" about={`What ${OS_NAME} lets ${APP_NAME} hear. ${APP_NAME} checks again each time you come back to this window.`} />
      <Card>
        <PermissionRow
          title="Microphone"
          body="Needed for every recording."
          icon={<MicIcon />}
          state={perms?.microphone}
          onRequest={async () => { await api.requestPermission("microphone"); await refreshPerms(); }}
          onSettings={() => api.openPrivacySettings("microphone")}
        />
        {hasSystemAudioPermission && (
          <PermissionRow
            title="System audio"
            body="Needed to hear the other people on calls."
            icon={<SpeakerIcon />}
            state={perms?.system_audio}
            onRequest={async () => { await api.requestPermission("system-audio"); await refreshPerms(); }}
            onSettings={() => api.openPrivacySettings("system-audio")}
          />
        )}
      </Card>
    </>
  );
}

export function IntegrationsSection({ notify }: SettingsView) {
  const { folders } = useFolders();
  const how = folders.length > 0
    ? "Open the settings of a folder (the ⋯ beside its name) and choose Connect Claude. Claude can then read that folder, and no other."
    : "Make a folder and give it a Claude account. Then choose Connect Claude in its settings. Claude can read that folder, and no other.";
  return (
    <>
      <SectionHead title="Integrations" about="Use your meetings from other apps." />
      <Card title="Use your meetings in Claude" note={NOT_ON_THE_WEB}>
        <Row title="Connect Claude to a folder" help={how} />
      </Card>
      <OldEntries notify={notify} />
    </>
  );
}

export function UpdatesSection({ prefs, changePrefs, notify }: SettingsView) {
  const [status, setStatus] = useUpdateStatus();
  const [asked, setAsked] = useState(false);
  const check = async () => {
    setAsked(true);
    try {
      setStatus(await api.checkUpdates());
    } catch (e) {
      notify(errorText(e), "error");
    }
  };
  const line = !status
    ? ""
    : !status.supported
      ? "Updates work only in the installed app."
      : status.checking
        ? "Checking…"
        : status.ready
          ? `${APP_NAME} ${status.ready} is downloaded. It installs when you restart or quit ${APP_NAME}.`
          : status.error || (asked || status.checked_secs_ago !== null ? `${APP_NAME} is up to date.` : "");
  return (
    <>
      <SectionHead title="Updates" about={`New versions of ${APP_NAME}, from GitHub.`} />
      <Card>
        <Row title={<>{APP_NAME} <span className="mono">{status?.current ?? ""}</span></>} help={<span role="status">{line}</span>}>
          {status?.ready ? (
            <button className="btn btn-primary" onClick={() => restart(notify)}>Restart to update</button>
          ) : (
            <button className="btn btn-quiet" onClick={check} disabled={!status?.supported || status.checking}>Check now</button>
          )}
        </Row>
        <ToggleRow
          title="Update automatically"
          help={`Check for updates and download them in the background. They install when you restart or quit ${APP_NAME}.`}
          checked={prefs.auto_update}
          onChange={(on) => changePrefs({ ...prefs, auto_update: on })}
        />
      </Card>
    </>
  );
}

export function AboutSection({ boot, notify }: SettingsView) {
  const [reporting, setReporting] = useState(false);
  return (
    <>
      <header className="set-about">
        <Logo size={48} />
        <div>
          <h1 id="set-title" tabIndex={-1}>{APP_NAME}</h1>
          <p>A meeting notepad for {OS_NAME}. Notes in your words, transcribed on your {DEVICE}.</p>
        </div>
      </header>
      <Card note={`${APP_NAME} and minutes-core are MIT licensed.`}>
        <Row title="Version"><span className="mono set-value">{boot.version}</span></Row>
        <Row title="Built on minutes-core" help="Local transcription, speaker separation, voice recognition and the Markdown files.">
          <span className="mono set-value">{boot.upstream_tag}</span>
        </Row>
        <Row title="Third-party notices" help={`The licenses of the other software in ${APP_NAME}, and of the speech models.`}>
          <button className="btn btn-quiet" onClick={() => api.openThirdPartyNotices().catch((e) => notify(errorText(e), "error"))}>Open</button>
        </Row>
      </Card>
      <Card>
        <Row title="Report a problem" help="Write what happened. You see everything that goes with it, and you send it yourself, by email or as a file.">
          <button className="btn btn-quiet" onClick={() => setReporting(true)}>Report…</button>
        </Row>
      </Card>
      {reporting && <ReportProblem meeting={null} onClose={() => setReporting(false)} notify={notify} />}
    </>
  );
}

export function ResetSection({ openReset }: SettingsView) {
  return (
    <>
      <SectionHead title="Start over" about={`Reset ${APP_NAME} to a fresh install.`} danger />
      <Card danger>
        <Row title={`Reset ${APP_NAME}`} help="Clears your settings and runs setup again. You choose what happens to your meetings, speech models and voices.">
          <button className="btn btn-danger" onClick={(e) => openReset(e.currentTarget)}>Reset {APP_NAME}…</button>
        </Row>
      </Card>
    </>
  );
}
