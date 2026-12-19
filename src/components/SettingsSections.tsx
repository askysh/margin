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
import { CALENDAR_GOOGLE, CALENDAR_HELP, CALENDAR_TITLE, canRecordCalls, DEVICE, GLOBAL_SHORTCUT, hasAppleSpeech, hasCalendar, hasGpuSwitch, hasOpenAtLogin, hasRecordingChip, keys, SHOW_IN_FILES, TRAY } from "../platform";

type Save = (patch: Partial<Settings>) => void;

/** The live transcript engines (D56). The values match applespeech.rs `LOCALES`. */
const LIVE_CHOICES: Choice<string>[] = [
  { value: "whisper", label: "Whisper, with the speech model" },
  { value: "hi-IN", label: "Apple Speech, Hindi and English" },
  { value: "en-IN", label: "Apple Speech, English (India)" },
  { value: "en-US", label: "Apple Speech, English (US)" },
];

export function GeneralSection({ s, save, options }: SettingsView) {
  const changeFolder = async () => {
    const chosen = await open({ directory: true, multiple: false, title: "Choose where to save meetings", defaultPath: s.output_dir });
    if (typeof chosen === "string") save({ output_dir: chosen });
  };
  return (
    <>
      <SectionHead title="General" about="Your name, where meetings are saved, privacy, and how Margin starts." />
      <Card>
        <NameRow s={s} save={save} />
      </Card>
      <Card title="Meetings" note="Changing the folder affects new meetings. Meetings already saved stay where they are.">
        <Row title="Meetings folder" help={<><span className="path">{tildify(s.output_dir)}</span><SyncNote dir={s.output_dir} onChoose={changeFolder} className="set-help" /></>}>
          <button className="btn btn-quiet" onClick={() => api.reveal(s.output_dir)}>{SHOW_IN_FILES}</button>
          <button className="btn btn-quiet" onClick={changeFolder}>Change…</button>
        </Row>
        <SelectRow
          id="set-keep-audio"
          label="Keep audio"
          help="Transcripts and notes are always kept. Older audio files are deleted for good."
          value={s.keep_audio_days ?? 0}
          choices={(options?.keep_audio_days ?? [0]).map((d) => ({ value: d, label: d === 0 ? "Forever" : `For ${d} days` }))}
          onChange={(d) => save({ keep_audio_days: d })}
        />
        <ToggleRow
          title={`Keep audio on this ${DEVICE}`}
          help="When a meeting is ready, its audio moves out of the meetings folder into Margin's own folder, so a synced folder gets only the transcript and notes. The meeting still plays its audio here. Keep audio applies to it too."
          checked={s.local_audio ?? false}
          onChange={(on) => save({ local_audio: on })}
        />
      </Card>
      <Card title="Privacy">
        <ToggleRow
          title="Hide Margin from screen sharing"
          help="People on a call do not see Margin when you share your screen. Screenshots leave Margin out too."
          checked={s.hide_from_screen_share ?? false}
          onChange={(on) => save({ hide_from_screen_share: on })}
        />
      </Card>
      {hasOpenAtLogin && (
        <Card title="Startup">
          <ToggleRow
            title="Open Margin when you log in"
            help={`Margin waits in the ${TRAY}, ready for your first meeting.`}
            checked={s.open_at_login ?? false}
            onChange={(on) => save({ open_at_login: on })}
          />
        </Card>
      )}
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

export function RecordingSection({ s, save, options, prefs, changePrefs }: SettingsView) {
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
          help="Used for calls and in-person meetings. If it isn't connected, Margin uses the system default."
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
        {canRecordCalls && (
          <ToggleRow
            title="Suggest recording when a call starts"
            help="Shows a banner when Zoom, Teams or another call app opens."
            checked={s.call_detection ?? true}
            onChange={(on) => save({ call_detection: on })}
          />
        )}
        {hasCalendar && (
          <ToggleRow title={CALENDAR_TITLE} help={`${CALENDAR_HELP} ${CALENDAR_GOOGLE}`} checked={s.calendar ?? false} onChange={(on) => save({ calendar: on })} />
        )}
        <ToggleRow
          title="Keyboard shortcut in every app"
          help={<>Start and stop recording from any app with <kbd className="kbd">{GLOBAL_SHORTCUT}</kbd>. Inside Margin, {keys("⌘⇧R and ⌘⇧I work", "Ctrl+Shift+R works")} without this.</>}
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
      {(hasRecordingChip || hasAppleSpeech) && (
      <Card title="During a recording">
        <ToggleRow
          title="Show the recording chip"
          help="When a recording starts, the Margin window hides and a small chip shows the time at the right edge of the screen. Click the chip to open your notes. Drag it up or down to move it."
          checked={prefs.recording_chip}
          onChange={(on) => changePrefs({ ...prefs, recording_chip: on })}
        />
        <SelectRow
          id="live-transcript"
          label="Live transcript"
          help="Apple Speech runs on the Neural Engine, so it does not slow down a meeting that Margin is still transcribing. Hindi and English writes the Hindi in Latin letters. It needs macOS 26. The final transcript always uses the speech model in Transcription."
          value={prefs.live_transcript}
          choices={LIVE_CHOICES}
          onChange={(v) => changePrefs({ ...prefs, live_transcript: v })}
        />
        {hasRecordingChip && (
          <ToggleRow
            title="Snap the shared screen when it changes"
            help="During a call, Margin saves a picture of the call or browser window when its content changes, at most every 20 seconds, and reads its text into the meeting. Margin's own windows are never in it. macOS asks for Screen Recording at your first call."
            checked={prefs.screen_auto_capture}
            onChange={(on) => changePrefs({ ...prefs, screen_auto_capture: on })}
          />
        )}
      </Card>
      )}
    </>
  );
}

/** The Hindi + English model has no download, so it gets its own row with a file chooser
 * beside the speech model buttons (D104). */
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
            help="Makes the transcript much faster on a PC with a graphics card. Turn it off if Margin stops while it transcribes, or if the transcript is wrong. A change applies when you start Margin Notes again."
            checked={prefs.use_gpu}
            onChange={(on) => changePrefs({ ...prefs, use_gpu: on })}
          />
        )}
      </Card>
      <Card>
        <SelectRow
          id="set-language"
          label="Language spoken in meetings"
          help="Choose one only if auto-detect gets your meetings wrong. For meetings that mix two languages, such as Hindi and English, keep Auto-detect and use the Best model."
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
            help="Better tells similar voices apart, about 3 times fewer mix-ups. Slower: 7 min per hour of meeting. 32 MB download."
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
      help="Margin transcribes the meeting while it records, so less is left to do after you press Stop. How much less depends on your Mac and the model. Uses more battery while recording."
      checked={s.rolling_transcription ?? true}
      onChange={(on) => save({ rolling_transcription: on })}
    />
  );
}

export function SummariesSection({ s, save, options, backends }: SettingsView) {
  return (
    <>
      <SectionHead title="Summaries" about="Who writes a summary after each meeting, and how." />
      <Card title="Written by" plain>
        <SummaryChoice backends={backends} value={s} onChange={(v) => save(v)} />
      </Card>
      {s.summary_engine !== "none" && <SummaryOptions s={s} options={options} save={save} />}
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
          help="Models such as qwen3 think before they answer, and often run past the 2-minute limit for a summary. With this on, they answer at once."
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

export function KnowledgeSection({ s, save, notify }: SettingsView) {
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
          help={s.knowledge_path ? "Adds a page for each person and a dated log entry for each meeting." : "Choose a wiki folder first."}
          checked={s.knowledge_enabled ?? false}
          disabled={!s.knowledge_path}
          onChange={(on) => save({ knowledge_enabled: on })}
        />
      </Card>
      {s.knowledge_enabled && <KnowledgeReview notify={notify} />}
      <MeaningSearch />
      <Card title="After each meeting">
        <TextRow
          id="set-post-record"
          label="Run this command"
          help="Margin runs it when a meeting is ready, with the meeting file's path added at the end. Leave it empty to run nothing."
          placeholder="/path/to/script.sh"
          value={s.post_record ?? ""}
          onSave={(text) => save({ post_record: text })}
        />
        <Row title="Margin Desk" help="Turns each meeting into tasks, notes pages and a searchable brain on this Mac.">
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

/** The one Ollama model that writes summaries and titles (D110). A download starts only from the button. */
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
  const kept = view && (view.state === "ready" || view.state === "loaded") ? ` Stays in memory for ${view.keep_alive.replace("m", " minutes")} after each use.` : "";
  return (
    <Row title={<>Model <span className="mono">{model}</span></>} help={<span className={error ? "download-error" : undefined}>{error ?? line + kept}</span>}>
      {view?.state === "not_installed" && (
        <button className="btn btn-quiet" disabled={pulling} onClick={pull}>{pulling ? "Downloading…" : "Download"}</button>
      )}
    </Row>
  );
}
