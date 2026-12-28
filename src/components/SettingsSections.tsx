import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errorText, type BrainView, type Settings, type SettingsOptions } from "../api";
import { tildify } from "../util";
import { DownloadProgress, MODEL_CHOICES, useLocalModel } from "./Models";
import { HINGLISH, localModelLine } from "../localModel";
import { SummaryChoice } from "./SummaryChoice";
import { KnowledgeReview } from "./KnowledgeReview";
import { MeaningSearch } from "./MeaningSearch";
import { Card, Row, SectionHead, SelectRow, TextRow, ToggleRow, type Choice } from "./SettingsRows";
import type { SettingsView } from "./Settings";
import { SyncNote } from "./SyncNote";
import { TEXT_SIZES } from "../textSize";
import { ClaudeAccountsCard } from "./ClaudeAccounts";
import { APP_NAME, DEVICE, GLOBAL_SHORTCUT, hasAppleSpeech, hasGpuSwitch, isWindows, keys, LOGIN_BLOCKED, LOGIN_TITLE, SHOW_IN_FILES, TRAY } from "../platform";

type Save = SettingsView["save"];

/** The live transcript engines (D56). The values match applespeech.rs `LOCALES`. */
const LIVE_CHOICES: Choice<string>[] = [
  { value: "whisper", label: "Whisper, with the speech model" },
  { value: "hi-IN", label: "Apple Speech, Hindi and English" },
  { value: "en-IN", label: "Apple Speech, English (India)" },
  { value: "en-US", label: "Apple Speech, English (US)" },
];

export function GeneralSection({ s, save, options, prefs, changePrefs }: SettingsView) {
  const [again, setAgain] = useState<string[]>([]);
  const changeFolder = async () => {
    const chosen = await open({ directory: true, multiple: false, title: "Choose where to save meetings", defaultPath: s.output_dir });
    if (typeof chosen !== "string" || (await save({ output_dir: chosen }))) return;
    setAgain((await api.homeNotes().catch(() => null))?.accounts.map((a) => a.name) ?? []);
  };
  return (
    <>
      <SectionHead title="General" about={`Your name, where meetings are saved, privacy, and how ${APP_NAME} starts.`} />
      <Card>
        <NameRow s={s} save={save} />
        <SelectRow
          id="set-text-size"
          label="Text size"
          help={`Also ${keys("⌘+, ⌘− and ⌘0", "Ctrl+Plus, Ctrl+Minus and Ctrl+0")}. The recording chip keeps its size.`}
          value={prefs.text_size ?? 100}
          choices={TEXT_SIZES.map((n) => ({ value: n, label: n === 100 ? "100% (standard)" : `${n}%` }))}
          onChange={(text_size) => changePrefs({ ...prefs, text_size })}
        />
      </Card>
      <Card title="Meetings" note="Changing the folder affects new meetings. Meetings already saved stay where they are.">
        <Row title="Meetings folder" help={<><span className="path">{tildify(s.output_dir)}</span><SyncNote dir={s.output_dir} onChoose={changeFolder} className="set-help" />{again.length > 0 && <span className="set-help" role="status">Choose the Claude account again for {again.join(", ")}. An account counts only for the place where you chose it. The start page has a button for each folder.</span>}</>}>
          <button className="btn btn-quiet" onClick={() => api.reveal(s.output_dir)}>{SHOW_IN_FILES}</button>
          <button className="btn btn-quiet" onClick={changeFolder}>Change…</button>
        </Row>
        <SelectRow
          id="set-keep-audio"
          label="Keep audio"
          help={`Transcripts and notes are always kept. Older audio files in the meetings folder are deleted for good. Audio that Margin moved to its own folder goes to the Trash. A meeting that is marked to keep its audio keeps it.`}
          value={s.keep_audio_days ?? 0}
          choices={(options?.keep_audio_days ?? [0]).map((d) => ({ value: d, label: d === 0 ? "Forever" : `For ${d} days` }))}
          onChange={(d) => save({ keep_audio_days: d })}
        />
        <ToggleRow
          title={`Keep audio on this ${DEVICE}`}
          help={`When a meeting is ready, its audio moves out of the meetings folder into ${options?.local_audio_dir ? tildify(options.local_audio_dir) : "a folder of its own"}, so a synced folder gets only the transcript and notes. The meeting still plays its audio here. Keep audio applies to it too. If you uninstall ${APP_NAME}, this folder stays.`}
          checked={s.local_audio ?? false}
          onChange={(on) => save({ local_audio: on })}
        />
      </Card>
      <Card title="Privacy">
        <ToggleRow
          title={`Hide ${APP_NAME} from screen sharing`}
          help={`People on a call do not see ${APP_NAME} when you share your screen. Screenshots leave ${APP_NAME} out too.`}
          checked={s.hide_from_screen_share ?? false}
          onChange={(on) => save({ hide_from_screen_share: on })}
        />
      </Card>
      <Card title="Startup">
        <ToggleRow
          title={LOGIN_TITLE}
          help={s.open_at_login_blocked ? LOGIN_BLOCKED[s.open_at_login_blocked] : `${APP_NAME} waits in the ${TRAY}, ready for your first meeting.`}
          checked={s.open_at_login ?? false}
          disabled={!!s.open_at_login_blocked}
          onChange={(on) => save({ open_at_login: on })}
        />
      </Card>
    </>
  );
}

/** Saved when the field loses focus or on Return, not on every key. */
function NameRow({ s, save }: { s: Settings; save: Save }) {
  const [draft, setDraft] = useState(s.user_name);
  return (
    <Row title="Name in transcripts" help="Labels what you say. Summaries use it too." htmlFor="set-name">
      <input
        id="set-name"
        className="field set-input"
        value={draft}
        aria-describedby="set-name-help"
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
        onBlur={() => draft !== s.user_name && save({ user_name: draft })}
      />
    </Row>
  );
}

export function RecordingSection({ s, save, options, prefs, changePrefs, perms, refreshPerms }: SettingsView) {
  const device = s.input_device ?? "";
  const devices = options?.input_devices ?? [];
  const mics: Choice<string>[] = [
    { value: "", label: "System default" },
    ...devices.map((d) => ({ value: d, label: d })),
    ...(device && !devices.includes(device) ? [{ value: device, label: `${device} (not connected)` }] : []),
  ];
  const silence = (options?.silence_stop_minutes ?? [s.silence_stop_minutes ?? 30]).map((m) => ({ value: m, label: minutesLabel(m) }));
  return (
    <>
      <SectionHead title="Recording" about="The microphone, when a recording stops by itself, and ways to start one." />
      <Card title="Capture">
        <SelectRow
          id="set-mic"
          label="Microphone"
          help={`Used for calls and in-person meetings. If it isn't connected, ${APP_NAME} uses the system default.`}
          value={device}
          choices={mics}
          onChange={(d) => save({ input_device: d })}
        />
        <SelectRow
          id="set-silence"
          label="Stop after silence"
          help="Stops and saves a recording after this long with no sound. A call that is still going keeps recording."
          value={s.silence_stop_minutes ?? 30}
          choices={silence}
          onChange={(m) => save({ silence_stop_minutes: m })}
        />
      </Card>
      <Card title="Starting and stopping">
        <ToggleRow
          title="Suggest recording when a call starts"
          help="Shows a banner when Zoom, Teams, a browser or another call app starts to use the microphone."
          checked={s.call_detection ?? true}
          onChange={(on) => save({ call_detection: on })}
        />
        <ToggleRow
          title="Keyboard shortcut in every app"
          help={<>Start and stop recording from any app with <kbd className="kbd">{GLOBAL_SHORTCUT}</kbd>. Inside {APP_NAME}, {keys("⌘⇧R and ⌘⇧I work", "Ctrl+Shift+R works")} without this.</>}
          checked={prefs.record_shortcut}
          onChange={(on) => changePrefs({ ...prefs, record_shortcut: on })}
        />
        <ToggleRow
          title="Sounds"
          help="Play a sound when a recording starts, stops and is ready."
          checked={prefs.sound_cues}
          onChange={(on) => changePrefs({ ...prefs, sound_cues: on })}
        />
      </Card>
      <Card title="During a recording">
        <ToggleRow
          title="Show the recording chip"
          help={`When a recording starts, the ${APP_NAME} window hides and a small chip shows the time at the right edge of the screen. Click the chip to open your notes. Drag it up or down to move it.`}
          checked={prefs.recording_chip}
          onChange={(on) => changePrefs({ ...prefs, recording_chip: on })}
        />
        {hasAppleSpeech && (
          <SelectRow
            id="live-transcript"
            label="Live transcript"
            help={`Apple Speech runs on the Neural Engine, so it does not slow down a meeting that ${APP_NAME} is still transcribing. Hindi and English writes the Hindi in Latin letters. It needs macOS 26. The final transcript always uses the speech model in Transcription.`}
            value={prefs.live_transcript}
            choices={LIVE_CHOICES}
            onChange={(v) => changePrefs({ ...prefs, live_transcript: v })}
          />
        )}
        {!isWindows && (
          <ToggleRow
            title="Snap the shared screen when it changes"
            help={`Works for a Zoom call, and for Google Meet installed as an app. ${APP_NAME} saves a picture of the call window when it changes, at most every 20 seconds, and reads its text. For a call in a browser or in Teams, use the Snap button. The pictures and the text stay on this Mac, and the people on the call are not told.${prefs.screen_auto_capture && perms && perms.screen_recording !== "granted" ? ` It does nothing now: allow Screen Recording in Permissions, then quit and reopen ${APP_NAME}.` : ""}`}
            checked={prefs.screen_auto_capture}
            onChange={async (on) => {
              await changePrefs({ ...prefs, screen_auto_capture: on });
              if (!on) return;
              await api.requestPermission("screen-recording").catch(() => {});
              await refreshPerms();
            }}
          />
        )}
      </Card>
    </>
  );
}

/** The Hindi + English model has no download, so it gets its own row with a file chooser
 * beside the speech model buttons (D204). */
function HinglishRow({ s, save, onAdded }: { s: Settings; save: Save; onAdded: () => void }) {
  const inUse = s.model === HINGLISH.id;
  const local = useLocalModel(() => {
    onAdded();
    save({ model: HINGLISH.id });
  });
  const line = localModelLine(local.status?.state, inUse);
  return (
    <Row
      title={<>{HINGLISH.title} <span className="mono option-size">{HINGLISH.size}</span></>}
      help={<>{HINGLISH.body} <span className={local.error ? "download-error" : undefined}>{local.error ?? line.status}</span></>}
    >
      {line.canUse && <button className="btn btn-quiet" onClick={() => save({ model: HINGLISH.id })}>Use it</button>}
      <button className="btn btn-quiet" disabled={local.busy} onClick={local.choose}>{local.busy ? "Adding…" : line.action}</button>
    </Row>
  );
}

export function TranscriptionSection({ s, save, options, prefs, changePrefs }: SettingsView) {
  // A file added while its model is already chosen changes what the download shows.
  const [filesAdded, setFilesAdded] = useState(0);
  return (
    <>
      <SectionHead title="Transcription" about={`Speech becomes text on this ${DEVICE}. Nothing is uploaded.`} />
      <Card title="Speech model">
        <div className="set-pad">
          <div className="options options-row" role="radiogroup" aria-label="Speech model">
            {MODEL_CHOICES.map((m) => (
              <button key={m.id} role="radio" aria-checked={s.model === m.id} className={`option ${s.model === m.id ? "on" : ""}`} onClick={() => save({ model: m.id })}>
                <span className="option-title">{m.title} <span className="mono option-size">{m.size}</span></span>
                <span className="option-body">{m.body}</span>
              </button>
            ))}
          </div>
          <DownloadProgress compact key={`${s.model}-${s.speaker_model ?? "legacy"}-${filesAdded}`} />
        </div>
        <HinglishRow s={s} save={save} onAdded={() => setFilesAdded((n) => n + 1)} />
        <RollingToggle s={s} save={save} />
        {hasGpuSwitch && (
          <ToggleRow
            title="Use the graphics card"
            help={`Makes the transcript much faster on a PC with a graphics card. Turn it off if ${APP_NAME} stops while it transcribes, or if the transcript is wrong. A change applies when you start ${APP_NAME} again.`}
            checked={prefs.use_gpu}
            onChange={(on) => changePrefs({ ...prefs, use_gpu: on })}
          />
        )}
      </Card>
      <Card>
        <SelectRow
          id="set-language"
          label="Language spoken in meetings"
          help="Choose one only if auto-detect gets your meetings wrong. For meetings that mix Hindi and English, keep Auto-detect and use the Hindi and English model."
          value={s.transcription_language ?? "auto"}
          choices={[{ value: "auto", label: "Auto-detect" }, ...(options?.languages ?? []).map((l) => ({ value: l.code, label: l.name }))]}
          onChange={(code) => save({ transcription_language: code })}
        />
        <ToggleRow
          title="Tell speakers apart"
          help="Labels who said what. Turn it off for faster processing without speaker names."
          checked={s.speaker_separation ?? true}
          onChange={(on) => save({ speaker_separation: on })}
        />
        {(s.speaker_separation ?? true) && (
          <SelectRow
            id="set-speaker-model"
            label="Speaker model"
            help={SPEAKER_MODEL_HELP}
            value={s.speaker_model ?? "legacy"}
            choices={[{ value: "legacy", label: "Standard (faster)" }, { value: "community-1", label: "Better (slower)" }]}
            onChange={(m) => save({ speaker_model: m })}
          />
        )}
        <TextRow
          id="set-vocabulary"
          label="Names and words to spell right"
          help="One per line: people, products, acronyms. The transcriber gets up to 8 of them as hints."
          placeholder={"Priya Raman\nKubernetes"}
          value={(s.vocabulary ?? []).join("\n")}
          onSave={(text) => save({ vocabulary: text.split("\n") })}
        />
      </Card>
    </>
  );
}

/** Rolling transcription (rolling.rs). It works with every model (DECISIONS.md D52). */
function RollingToggle({ s, save }: { s: Settings; save: Save }) {
  return (
    <ToggleRow
      title="Transcribe during the meeting"
      help={`${APP_NAME} transcribes the meeting while it records, so less is left to do after you press Stop. How much less depends on your ${DEVICE} and the model. Uses more battery while recording.`}
      checked={s.rolling_transcription ?? true}
      onChange={(on) => save({ rolling_transcription: on })}
    />
  );
}

export function SummariesSection({ s, save, options, backends, notify }: SettingsView) {
  return (
    <>
      <SectionHead title="Summaries" about="Who writes a summary after each meeting, and how." />
      <Card title="Written by" plain>
        <SummaryChoice backends={backends} value={s} onChange={(v) => save(v)} />
      </Card>
      {s.summary_engine !== "none" && <SummaryOptions s={s} options={options} save={save} />}
      <ClaudeAccountsCard notify={notify} />
    </>
  );
}

function SummaryOptions({ s, options, save }: { s: Settings; options: SettingsOptions | null; save: Save }) {
  return (
    <Card>
      {s.summary_engine === "ollama" && <BrainRow model={s.ollama_model} />}
      {s.summary_engine === "ollama" && (
        <ToggleRow
          title="Answer without thinking first"
          help="Models such as qwen3 think before they answer, and that can run past the 10-minute limit for each part of a meeting. With this on, they answer at once."
          checked={s.ollama_fast ?? true}
          onChange={(on) => save({ ollama_fast: on })}
        />
      )}
      <SelectRow
        id="set-summary-language"
        label="Summary language"
        value={s.summary_language ?? "auto"}
        choices={[{ value: "auto", label: "Same as the meeting" }, ...(options?.languages ?? []).map((l) => ({ value: l.name, label: l.name }))]}
        onChange={(name) => save({ summary_language: name })}
      />
      <TextRow
        id="set-summary-instructions"
        label="Instructions for summaries"
        help="Added to every new summary. Leave it empty for the standard summary."
        placeholder="For example: Start with decisions. Keep each point to one line."
        value={s.summary_instructions ?? ""}
        onSave={(text) => save({ summary_instructions: text })}
      />
    </Card>
  );
}

function minutesLabel(m: number): string {
  if (m === 0) return "Never";
  if (m % 60 === 0) return m === 60 ? "After 1 hour" : `After ${m / 60} hours`;
  return `After ${m} minutes`;
}

const KNOWLEDGE_FORMATS: Choice<"obsidian" | "wiki" | "para">[] = [
  { value: "obsidian", label: "Obsidian, with [[links]]" },
  { value: "wiki", label: "Plain Markdown pages" },
  { value: "para", label: "PARA folders" },
];

const NOT_WITH_FOLDERS = "Off now, because you have folders or hidden meetings.";

export const wikiHelp = (hasPath: boolean, folders: boolean) =>
  folders ? `${NOT_WITH_FOLDERS} It is one wiki for all meetings, so it would mix them.`
  : hasPath ? "Adds a page for each person and a dated log entry for each meeting." : "Choose a wiki folder first.";

export const commandHelp = (folders: boolean) =>
  folders ? `${NOT_WITH_FOLDERS} The command would get meetings of every folder.`
  : `${APP_NAME} runs it once for each new meeting, when your notes, the clean-up and the summary are in the file. The path of the file is added at the end. It does not run while you have folders or hidden meetings.`;

export const SPEAKER_MODEL_HELP =
  "Better mixed up similar voices about 3 times less in the one meeting we measured. It takes about 7 minutes for each hour, and a 32 MB download. On a slow computer, a long meeting can pass the limit of 15 minutes and get no speaker names. After a change, the voices you saved are not recognized until you name each person again.";

export function KnowledgeSection({ s, save, notify }: SettingsView) {
  const [folders, setFolders] = useState(false);
  useEffect(() => {
    api.foldersState().then((f) => setFolders(f.started)).catch(() => {});
  }, []);
  const chooseFolder = async () => {
    const chosen = await open({ directory: true, multiple: false, title: "Choose a folder for the knowledge wiki", defaultPath: s.knowledge_path || s.output_dir });
    if (typeof chosen === "string") save({ knowledge_path: chosen });
  };
  const useDesk = async () => {
    try {
      const found = await api.deskCommand();
      if (found) save({ post_record: found });
    } catch (e) {
      notify(errorText(e), "error");
    }
  };
  return (
    <>
      <SectionHead title="Knowledge" about="What Margin keeps from each meeting beyond the meeting itself." />
      <Card title="Knowledge wiki" note="Facts come from each meeting's people and, when Margin writes a summary, its decisions and action items. No model writes the wiki itself, so it holds nothing that is not in a meeting.">
        <Row title="Wiki folder" help={s.knowledge_path ? <span className="path">{tildify(s.knowledge_path)}</span> : "Not chosen"}>
          {s.knowledge_path && <button className="btn btn-quiet" onClick={() => api.reveal(s.knowledge_path!)}>{SHOW_IN_FILES}</button>}
          <button className="btn btn-quiet" onClick={chooseFolder}>Choose…</button>
        </Row>
        <SelectRow
          id="set-knowledge-format"
          label="Format"
          value={s.knowledge_adapter ?? "wiki"}
          choices={KNOWLEDGE_FORMATS}
          onChange={(a) => save({ knowledge_adapter: a })}
        />
        <ToggleRow
          title="Update the wiki after each meeting"
          help={wikiHelp(!!s.knowledge_path, folders)}
          checked={s.knowledge_enabled ?? false}
          disabled={!s.knowledge_path || (folders && !s.knowledge_enabled)}
          onChange={(on) => save({ knowledge_enabled: on })}
        />
      </Card>
      {s.knowledge_enabled && <KnowledgeReview notify={notify} />}
      <MeaningSearch />
      <Card title="After each meeting">
        <TextRow
          id="set-post-record"
          label="Run this command"
          help={commandHelp(folders)}
          placeholder="/path/to/script.sh"
          value={s.post_record ?? ""}
          onSave={(text) => save({ post_record: text })}
        />
        <Row title="Margin Desk" help={`Turns each meeting into tasks, notes pages and a searchable brain on this ${DEVICE}.`}>
          <button className="btn btn-quiet" onClick={useDesk}>Use Margin Desk</button>
        </Row>
      </Card>
    </>
  );
}

const BRAIN_LINES: Record<BrainView["state"], string> = {
  no_ollama: "Ollama isn't running.",
  not_installed: "Not downloaded.",
  ready: "Ready. It loads at the next summary.",
  loaded: "Loaded and ready.",
};

/** The download sizes in GB of the models that Margin names in its texts. Ollama tells the size
 * only after a download starts, and Margin does not ask the internet for it (D230). From the
 * manifests of `latest` on registry.ollama.ai, 28 December 2026. */
const DOWNLOAD_GB = new Map([["llama3.2", "2.0"], ["gemma3", "3.4"], ["qwen3", "5.2"]]);

/** What a download takes, or nothing for a model whose size Margin does not know. */
export function downloadSize(model: string): string {
  const size = DOWNLOAD_GB.get(model.replace(/:latest$/, ""));
  return size ? `The download has about ${size} GB.` : "";
}

/** The one Ollama model that writes summaries and titles (D210). A download starts only from the button. */
function BrainRow({ model }: { model: string }) {
  const [view, setView] = useState<BrainView | null>(null);
  const [pulling, setPulling] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    const read = () => api.brainState(model).then((v) => live && setView(v)).catch(() => {});
    read();
    // Ollama loads and unloads the model on its own, so the line follows it.
    const timer = window.setInterval(read, 15000);
    return () => {
      live = false;
      window.clearInterval(timer);
    };
  }, [model]);
  const pull = async () => {
    setPulling(true);
    setError(null);
    try {
      setView(await api.pullBrainModel(model));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setPulling(false);
    }
  };
  if (!model) return null;
  const line = view ? BRAIN_LINES[view.state] : "Checking…";
  const size = view?.state === "not_installed" ? ` ${downloadSize(model)}`.trimEnd() : "";
  const kept = view && (view.state === "ready" || view.state === "loaded") ? ` Stays in memory for ${view.keep_alive.replace("m", " minutes")} after each use.` : "";
  return (
    <Row title={<>Model <span className="mono">{model}</span></>} help={<span className={error ? "download-error" : undefined}>{error ?? line + size + kept}</span>}>
      {view?.state === "not_installed" && (
        <button className="btn btn-quiet" disabled={pulling} onClick={pull}>{pulling ? "Downloading…" : "Download"}</button>
      )}
    </Row>
  );
}
