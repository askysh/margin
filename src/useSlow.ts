import { useEffect, useState } from "react";

/** True when `waiting` lasts longer than `ms`. A page that waits for a file says so then, and
 * a file that opens at once shows no flash of text. */
export function useSlow(waiting: boolean, ms = 1000): boolean {
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    if (!waiting) return;
    const t = setTimeout(() => setSlow(true), ms);
    return () => {
      clearTimeout(t);
      setSlow(false);
    };
  }, [waiting, ms]);
  return waiting && slow;
}
