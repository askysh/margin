import { useState } from "react";
import { foldPeople, meetingPeople } from "../people";

/** The people of a meeting on one tidy line: names, not addresses, with the address in the
 * tooltip. A long list folds. A click shows the meetings with that person. */
export function PeopleLine({ attendees, userName, onPerson }: { attendees: string[]; userName: string; onPerson?: (raw: string) => void }) {
  const [open, setOpen] = useState(false);
  const people = meetingPeople(attendees, userName);
  if (people.length === 0) return null;
  const { shown, hidden } = foldPeople(people, open);
  return (
    <p className="people" aria-label="People">
      {shown.map((p, i) => (
        // The comma stays with its name, so a line never starts with one.
        <span key={p.raw} className="person">
          {onPerson ? (
            <button className="person-btn" title={`${p.address ? `${p.address}\n` : ""}Show meetings with ${p.name === "You" ? "you" : p.name}`} onClick={() => onPerson(p.raw)}>{p.name}</button>
          ) : (
            <span title={p.address ?? undefined}>{p.name}</span>
          )}
          {(i < shown.length - 1 || hidden > 0) && ","}
        </span>
      ))}
      {hidden > 0 && <button className="person-btn person-more" aria-expanded={false} onClick={() => setOpen(true)}>+{hidden} more</button>}
      {open && <button className="person-btn person-more" aria-expanded onClick={() => setOpen(false)}>Show fewer</button>}
    </p>
  );
}
