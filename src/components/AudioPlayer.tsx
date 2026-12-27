import { forwardRef, useEffect, useImperativeHandle, useRef, useState } from "react";
import { convertFileSrc } from "@tauri-apps/api/core";
import { api } from "../api";
import { clock } from "../util";
import { playerSecs } from "../times";
import { SHOW_IN_FILES } from "../platform";
import { useSlow } from "../useSlow";
import { nextSpeed, playerKey, SKIP_SECS, storedSpeed } from "../playerKeys";

export interface AudioHandle {
  /** Jump to `secs` and play from there. */
  playFrom: (secs: number) => void;
}

interface Props {
  path: string;
  /** The length from the meeting file, shown until the audio gives its own. */
  knownSecs: number | null;
  /** Called as playback moves (a few times a second). */
  onTime: (secs: number) => void;
}

const SPEED_PREF = "margin.speed";

/** A slim player for the meeting's recording: back, play, forward, time, a scrubber and the
 * speed (D127). */
export const AudioPlayer = forwardRef<AudioHandle, Props>(function AudioPlayer({ path, knownSecs, onTime }, ref) {
  const audio = useRef<HTMLAudioElement>(null);
  const [src, setSrc] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const [tries, setTries] = useState(0);
  const slow = useSlow(!src && !failed);
  const [playing, setPlaying] = useState(false);
  const [time, setTime] = useState(0);
  const [media, setMedia] = useState(0);
  const [speed, setSpeed] = useState(() => storedSpeed(readSpeed()));
  const duration = playerSecs(media, knownSecs);
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let live = true;
    setFailed(false);
    setSrc(null);
    setPlaying(false);
    setTime(0);
    api.meetingAudio(path).then((p) => live && setSrc(convertFileSrc(p)), () => live && setFailed(true));
    return () => {
      live = false;
    };
  }, [path, tries]);

  // play() rejects with AbortError when a pause or a new seek comes before it starts, for
  // example two timestamp clicks in a row. That is not a broken recording.
  const playFailed = (e: unknown) => {
    if ((e as DOMException | null)?.name !== "AbortError") setFailed(true);
  };

  useImperativeHandle(ref, () => ({
    playFrom(secs: number) {
      const el = audio.current;
      if (!el) return;
      el.currentTime = Math.max(0, secs);
      el.play().catch(playFailed);
    },
  }));

  // The handler reads the latest functions, so it is set once.
  const act = useRef({ toggle: () => {}, skip: (_: number) => {} });
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // Nothing while Settings covers the meeting, and nothing that another handler took.
      if (e.defaultPrevented || !root.current || root.current.closest(".shell.is-settings")) return;
      const at = e.target instanceof HTMLElement ? e.target : document.body;
      const action = playerKey({
        key: e.key,
        modified: e.metaKey || e.ctrlKey || e.altKey || e.shiftKey,
        repeat: e.repeat,
        tag: at.tagName.toLowerCase(),
        type: at instanceof HTMLInputElement ? at.type : "",
        editable: at.isContentEditable,
        byKeyboard: at.matches(":focus-visible"),
        // An open dialog keeps the keys, also when the focus is behind it. The question above
        // the meeting is no dialog, but its buttons need Space.
        inPopup: !!at.closest("[role=menu], .popover, .meeting-question") || !!document.querySelector("[aria-modal=true]"),
      });
      if (!action) return;
      e.preventDefault();
      if (action === "toggle") act.current.toggle();
      else act.current.skip(action === "back" ? -SKIP_SECS : SKIP_SECS);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  useEffect(() => {
    const el = audio.current;
    if (el) el.playbackRate = el.defaultPlaybackRate = speed;
  }, [speed, src]);

  if (failed)
    return (
      <p className="player-note">
        This recording can't be played here. <button className="link-btn" onClick={() => setTries((n) => n + 1)}>Try again</button>, or use {SHOW_IN_FILES} to open it.
      </p>
    );
  // A recording that is only in iCloud or OneDrive downloads before it can play.
  if (!src) return slow ? <p className="player-note" role="status">Getting the recording ready. If it is only in the cloud, it downloads first.</p> : null;

  const toggle = () => {
    const el = audio.current;
    if (!el) return;
    if (el.paused) el.play().catch(playFailed);
    else el.pause();
  };
  const moved = () => {
    const t = audio.current?.currentTime ?? 0;
    setTime(t);
    onTime(t);
  };
  const skip = (secs: number) => {
    const el = audio.current;
    if (!el) return;
    el.currentTime = Math.max(0, Math.min(duration || el.currentTime, el.currentTime + secs));
    moved();
  };
  act.current = { toggle, skip };
  const faster = () => {
    const next = nextSpeed(speed);
    setSpeed(next);
    try {
      window.localStorage.setItem(SPEED_PREF, String(next));
    } catch {
      // Not saved: the next launch plays at 1×.
    }
  };

  return (
    <div className="player" ref={root}>
      <button className="skip-btn mono" onClick={() => skip(-SKIP_SECS)} aria-label="Back 10 seconds" title="Back 10 seconds (←)">−10</button>
      <button className="play-btn" onClick={toggle} aria-label={playing ? "Pause recording" : "Play recording"} title={playing ? "Pause (Space)" : "Play (Space)"}>
        {playing ? (
          <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden><path d="M3 2h2v8H3zM7 2h2v8H7z" fill="currentColor" /></svg>
        ) : (
          <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden><path d="M3 1.8v8.4L10 6z" fill="currentColor" /></svg>
        )}
      </button>
      <button className="skip-btn mono" onClick={() => skip(SKIP_SECS)} aria-label="Forward 10 seconds" title="Forward 10 seconds (→)">+10</button>
      <span className="player-time mono">{clock(time)} / {clock(duration)}</span>
      <input
        className="scrub"
        type="range"
        min={0}
        max={duration}
        step={0.1}
        value={Math.min(time, duration)}
        onChange={(e) => {
          if (audio.current) audio.current.currentTime = Number(e.target.value);
          moved();
        }}
        aria-label="Position in recording"
        style={{ ["--pos" as string]: duration ? `${Math.min(1, time / duration) * 100}%` : "0%" }}
      />
      <button className="speed-btn mono" onClick={faster} aria-label={`Playback speed ${speed}×`} title="Playback speed. Click for the next one: 1×, 1.25×, 1.5×, 2×.">{speed}×</button>
      <audio
        ref={audio}
        src={src}
        preload="metadata"
        onLoadedMetadata={(e) => setMedia(e.currentTarget.duration)}
        onDurationChange={(e) => setMedia(e.currentTarget.duration)}
        onTimeUpdate={moved}
        onPlay={() => setPlaying(true)}
        onPause={() => setPlaying(false)}
        onEnded={() => setPlaying(false)}
        onError={() => setFailed(true)}
      />
    </div>
  );
});

function readSpeed(): string | null {
  try {
    return window.localStorage.getItem(SPEED_PREF);
  } catch {
    return null;
  }
}
