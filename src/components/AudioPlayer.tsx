import { forwardRef, useEffect, useImperativeHandle, useRef, useState } from "react";
import { convertFileSrc } from "@tauri-apps/api/core";
import { api } from "../api";
import { clock } from "../util";
import { playerSecs } from "../times";
import { SHOW_IN_FILES } from "../platform";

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

/** A slim player for the meeting's recording: play/pause, time and a scrubber. */
export const AudioPlayer = forwardRef<AudioHandle, Props>(function AudioPlayer({ path, knownSecs, onTime }, ref) {
  const audio = useRef<HTMLAudioElement>(null);
  const [src, setSrc] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const [playing, setPlaying] = useState(false);
  const [time, setTime] = useState(0);
  const [media, setMedia] = useState(0);
  const duration = playerSecs(media, knownSecs);

  useEffect(() => {
    let live = true;
    api.meetingAudio(path).then((p) => live && setSrc(convertFileSrc(p)), () => live && setFailed(true));
    return () => {
      live = false;
    };
  }, [path]);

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

  if (failed) return <p className="player-note">This recording can't be played here. Use {SHOW_IN_FILES} to open it.</p>;
  if (!src) return null;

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

  return (
    <div className="player">
      <button className="play-btn" onClick={toggle} aria-label={playing ? "Pause recording" : "Play recording"}>
        {playing ? (
          <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden><path d="M3 2h2v8H3zM7 2h2v8H7z" fill="currentColor" /></svg>
        ) : (
          <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden><path d="M3 1.8v8.4L10 6z" fill="currentColor" /></svg>
        )}
      </button>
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
