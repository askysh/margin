import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, on, type Settings, type SettingsOptions, type SpeakerModel } from "../api";
import { tildify } from "../util";
import { DownloadProgress } from "./Models";
import { MODEL_CHOICES, slowText } from "../models";
import { SummaryChoice } from "./SummaryChoice";
import { Card, Row, SectionHead, SelectRow, TextRow, ToggleRow, type Choice } from "./SettingsRows";
import type { SettingsView } from "./Settings";
import { SyncNote } from "./SyncNote";
import { speakerModelNote } from "../speakerModel";
import { TEXT_SIZES } from "../textSize";
import { PermissionsCard, VoicesCard } from "./SettingsMore";
import { APP_NAME, DEVICE, GLOBAL_SHORTCUT, hasAppleSpeech, hasGpuSwitch, keys, LOGIN_BLOCKED, LOGIN_TITLE, SHOW_IN_FILES, TRAY } from "../platform";

type Save = SettingsView["save"];

/** The live transcript engines (D56). The values match applespeech.rs `LOCALES`. */
const LIVE_CHOICES: Choice<string>[] = [
  { value: "whisper", label: "Whisper, with the speech model" },
  { value: "hi-IN", label: "Apple Speech, Hindi and English" },
  { value: "en-IN", label: "Apple Speech, English (India)" },
  { value: "en-US", label: "Apple Speech, English (US)" },
];

export function GeneralSection({ s, save, options, prefs, changePrefs, openReset }: SettingsView) {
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
          help="Transcripts and notes are always kept. Older audio files are deleted for good."
          value={s.keep_audio_days ?? 0}
          choices={(options?.keep_audio_days ?? [0]).map((d) => ({ value: d, label: d === 0 ? "Forever" : `For ${d} days` }))}
          onChange={(d) => save({ keep_audio_days: d })}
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
      <Card title="Start over" danger>
        <Row title={`Reset ${APP_NAME}`} help="Clears your settings and runs setup again. You choose what happens to your meetings, speech models and voices.">
          <button className="btn btn-danger" onClick={(e) => openReset(e.currentTarget)}>Reset {APP_NAME}…</button>
        </Row>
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

export function RecordingSection(view: SettingsView) {
  const { s, save, options, prefs, changePrefs } = view;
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
      <PermissionsCard {...view} />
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
      </Card>
    </>
  );
}

/** Shown when the last meetings say that this computer is too slow for the chosen model (D152). */
function SpeedNote({ model }: { model: string }) {
  const [speed, setSpeed] = useState<number | null>(null);
  useEffect(() => {
    let live = true;
    setSpeed(null);
    api.modelSpeed(model).then((v) => live && setSpeed(v)).catch(() => {});
    return () => { live = false; };
  }, [model]);
  const slow = slowText(model, speed);
  return slow ? <p className="set-help speed-note" role="note">{slow} A long meeting is then ready hours after Stop.</p> : null;
}

export function TranscriptionSection({ s, save, options, prefs, changePrefs }: SettingsView) {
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
          <SpeedNote model={s.model} />
          <DownloadProgress compact key={s.model} />
        </div>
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

export function SpeakersSection(view: SettingsView) {
  const { s, save } = view;
  return (
    <>
      <SectionHead title="Speakers" about="Who said what, and the people that new meetings name by voice." />
      <Card>
        <ToggleRow
          title="Tell speakers apart"
          help="Labels who said what. Turn it off for faster processing without speaker names."
          checked={s.speaker_separation ?? true}
          onChange={(on) => save({ speaker_separation: on })}
        />
        <SpeakerModelNote separation={s.speaker_separation ?? true} />
      </Card>
      <VoicesCard {...view} />
    </>
  );
}

/** The state of the speaker model after an update (D149). */
function SpeakerModelNote({ separation }: { separation: boolean }) {
  const [state, setState] = useState<SpeakerModel | null>(null);
  useEffect(() => {
    const refresh = () => api.speakerModel().then(setState).catch(() => {});
    refresh();
    // Margin sends it when the new model is in use, because the saved voices change then.
    const sub = on("voices", refresh);
    return () => { sub.then((off) => off()); };
  }, []);
  const note = speakerModelNote(state, separation);
  return note && <div className="set-row" role="status"><p className="set-help">{note}</p></div>;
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

export function SummariesSection({ s, save, options, backends }: SettingsView) {
  return (
    <>
      <SectionHead title="Summaries" about="Who writes a summary after each meeting, and how." />
      <Card title="Written by" plain note={s.summary_engine === "claude" && "Settings → Claude shows your Claude accounts, and the folders that use each one."}>
        <SummaryChoice backends={backends} value={s} onChange={(v) => save(v)} />
      </Card>
      {s.summary_engine !== "none" && <SummaryOptions s={s} options={options} save={save} />}
    </>
  );
}

function SummaryOptions({ s, options, save }: { s: Settings; options: SettingsOptions | null; save: Save }) {
  return (
    <Card>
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
