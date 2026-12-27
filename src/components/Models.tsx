import { useEffect, useState } from "react";
import { api, on, type ModelFile, type ModelProgress } from "../api";
import { bytes } from "../util";
import { DEVICE } from "../platform";

export const MODEL_CHOICES = [
  { id: "base", title: "Fast", size: "148 MB", body: "Quick and light. Fine for clear audio." },
  { id: "small", title: "Balanced", size: "488 MB", body: "Recommended for English. For Hindi and English together, choose Hindi and English." },
  { id: "large-v3-turbo", title: "Best", size: "2.1 GB", body: "Most accurate for English and other languages. Takes longer to download." },
  { id: "large-v3-turbo-hindi", title: "Hindi and English", size: "1.4 GB", body: "For meetings that mix the two. Many English words come out in Hindi letters." },
];

interface Props {
  compact?: boolean;
  /** Show nothing once recording works. Settings still shows the rest. */
  hideWhenReady?: boolean;
  /** A line shown under the bar until the download is done. */
  pendingNote?: string;
}

/** Progress of the speech-model download, and a retry when it fails. */
export function DownloadProgress({ compact, hideWhenReady, pendingNote }: Props) {
  const [files, setFiles] = useState<ModelFile[]>([]);
  const [progress, setProgress] = useState<Record<string, ModelProgress>>({});
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const refresh = () => api.modelsStatus().then(setFiles).catch(() => {});
    refresh();
    const sub = on<ModelProgress>("model-progress", (p) => {
      if (p.error) setError(p.error);
      setProgress((prev) => ({ ...prev, [p.id]: p }));
      if (p.all_done && !p.error) {
        // A model chosen while another one was downloading is fetched now.
        api.modelsStatus().then((f) => {
          setFiles(f);
          if (f.some((x) => !x.installed)) api.downloadModels().catch(() => {});
        }).catch(() => {});
      } else if (p.finished) refresh();
      // Also catches a download for a model this view didn't know about yet.
      else setFiles((f) => (f.some((x) => x.id === p.id) ? f : (refresh(), f)));
    });
    return () => { sub.then((u) => u()); };
  }, []);

  if (!files.length) return null;
  const total = files.reduce((n, f) => n + (progress[f.id]?.total || f.approx_bytes), 0);
  const done = files.reduce((n, f) => n + (f.installed ? progress[f.id]?.total || f.approx_bytes : progress[f.id]?.downloaded ?? 0), 0);
  const all = files.every((f) => f.installed);
  const recordingWaits = files.some((f) => !f.installed && !f.optional);
  if (!recordingWaits && hideWhenReady) return null;
  const pct = all ? 100 : Math.min(99, Math.floor((done / Math.max(1, total)) * 100));

  return (
    <div className={`download ${compact ? "compact" : ""} ${all ? "is-ready" : ""}`}>
      <div className="download-head">
        <span>{all ? "Speech models ready" : error ? "Download stopped" : "Downloading speech models"}</span>
        <span className="mono">{all ? `${bytes(total)} on this ${DEVICE}` : `${bytes(done)} of ${bytes(total)}`}</span>
      </div>
      <div className="bar" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
        <div className="bar-fill" style={{ width: `${pct}%` }} />
      </div>
      {recordingWaits && !error && pendingNote && <p className="download-note">{pendingNote}</p>}
      {error && (
        <p className="download-error">
          {error} <button className="link-btn" onClick={() => { setError(null); api.downloadModels(); }}>Try again</button>
        </p>
      )}
    </div>
  );
}
