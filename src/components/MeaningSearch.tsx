import { useEffect, useState } from "react";
import { api, errorText, on, type MeaningView } from "../api";
import { Card, Row, ToggleRow } from "./SettingsRows";

/** Settings → Knowledge → Search by meaning (D215). Off by default. The model downloads only
 * from the Download button, and the switch stays off until the model is here. */
export function MeaningSearch() {
  const [view, setView] = useState<MeaningView | null>(null);
  const [downloading, setDownloading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    api.meaningState().then((v) => live && setView(v)).catch(() => {});
    const stop = on<MeaningView>("meaning-index", (v) => live && setView(v));
    return () => {
      live = false;
      stop.then((f) => f());
    };
  }, []);
  const run = async (task: () => Promise<MeaningView>) => {
    setError(null);
    try {
      setView(await task());
    } catch (e) {
      setError(errorText(e));
    }
  };
  const download = async () => {
    setDownloading(true);
    await run(api.downloadMeaningModel);
    setDownloading(false);
  };
  if (!view) return null;
  const help = !view.helper
    ? "This build of Margin does not have the helper that search by meaning needs."
    : view.indexing
      ? `Reading meetings: ${view.indexing[0]} of ${view.indexing[1]}.`
      : "Search also finds meetings that talk about the same thing in other words. Everything stays on this computer.";
  return (
    <Card title="Search by meaning" note={error ? <span className="download-error">{error}</span> : undefined}>
      <ToggleRow
        title="Search by meaning"
        help={help}
        checked={view.on}
        disabled={!view.helper || !view.model}
        onChange={(want) => run(() => api.setMeaningSearch(want))}
      />
      {view.helper && !view.model && (
        <Row title="Meaning model" help="EmbeddingGemma, about 310 MB. It downloads only when you click Download.">
          <button className="btn btn-quiet" disabled={downloading} onClick={download}>{downloading ? "Downloading…" : "Download"}</button>
        </Row>
      )}
    </Card>
  );
}
