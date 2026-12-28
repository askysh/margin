import { useEffect, useRef, useState } from "react";
import { api, errorText, type KnowledgeReview as Review, type ReviewFact } from "../api";
import { Card, Row } from "./SettingsRows";

/** Settings → Knowledge → Review (D214): facts below the threshold, and people who may be one.
 * Nothing goes into the wiki or merges without a click. */
export function KnowledgeReview({ notify }: { notify: (t: string, tone?: "info" | "error") => void }) {
  const [review, setReview] = useState<Review | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  // Read once when the section opens. The ref keeps a new notify function from reading again.
  const notifyRef = useRef(notify);
  notifyRef.current = notify;
  useEffect(() => {
    let live = true;
    api.knowledgeReview().then((r) => live && setReview(r)).catch((e) => notifyRef.current(errorText(e), "error"));
    return () => { live = false; };
  }, []);

  const run = async (key: string, action: () => Promise<Review>, done: string) => {
    setBusy(key);
    try {
      setReview(await action());
      notify(done);
    } catch (e) {
      notify(errorText(e), "error");
      // A refused decision can drop its fact from the list (the meeting changed): show the list as it is now.
      api.knowledgeReview().then(setReview).catch(() => {});
    } finally {
      setBusy(null);
    }
  };

  if (!review) return null;
  if (review.folders) return <Card title="Review" note="The wiki is off, because it is one wiki for all meetings and you use folders. Nothing can go into it or merge.">{null}</Card>;
  const empty = review.facts.length === 0 && review.people.length === 0;
  return (
    <Card title="Review" note={empty ? "Nothing to review. Facts that Margin is not sure of wait here before they go into the wiki." : "Margin was not sure of these. Each goes into the wiki only when you accept it."}>
      {review.facts.map((f) => (
        <FactRow
          key={f.id}
          fact={f}
          busy={busy === f.id}
          onAccept={(text) => run(f.id, () => api.knowledgeDecide(f.id, true, text), "Added to the wiki.")}
          onReject={() => run(f.id, () => api.knowledgeDecide(f.id, false, null), "Left out of the wiki.")}
        />
      ))}
      {review.people.map((group) => (
        <Row key={group.join("|")} title={`Maybe one person: ${group.join(", ")}`} help={`Merge files every fact under ${group[0]}.`}>
          {group.slice(1).map((name) => (
            <button
              key={name}
              className="btn btn-quiet"
              disabled={busy !== null}
              onClick={() => run(group.join("|"), () => api.knowledgeMerge(name, group[0]), `${name} is now part of ${group[0]}.`)}
            >
              Merge {name}
            </button>
          ))}
        </Row>
      ))}
    </Card>
  );
}

function FactRow({ fact, busy, onAccept, onReject }: { fact: ReviewFact; busy: boolean; onAccept: (text: string) => void; onReject: () => void }) {
  const [editing, setEditing] = useState(false);
  const [text, setText] = useState(fact.text);
  // Every row has the same three buttons, so each one says which fact it acts on.
  const which = `the fact about ${fact.person_name}: ${fact.text.length > 60 ? `${fact.text.slice(0, 60)}…` : fact.text}`;
  return (
    <Row
      title={fact.person_name}
      help={editing ? (
        <input className="field" aria-label={`Fact about ${fact.person_name}`} value={text} maxLength={500} autoFocus onChange={(e) => setText(e.target.value)} />
      ) : (
        <>{fact.text} <span className="mono">{fact.source_date}</span></>
      )}
    >
      <button className="btn btn-quiet" aria-label={`Accept ${which}`} disabled={busy || !text.trim()} onClick={() => onAccept(text)}>Accept</button>
      {!editing && <button className="btn btn-quiet" aria-label={`Edit ${which}`} disabled={busy} onClick={() => setEditing(true)}>Edit</button>}
      <button className="btn btn-quiet" aria-label={`Reject ${which}`} disabled={busy} onClick={onReject}>Reject</button>
    </Row>
  );
}
