// The speech models that Settings and setup offer, and what the app says about their speed.
import { DEVICE, isWindows } from "./platform";

export const MODEL_CHOICES = [
  { id: "base", title: "Fast", size: "148 MB", body: "Quick and light. Fine for clear audio." },
  { id: "small", title: "Balanced", size: "488 MB", body: "Recommended for English. For Hindi and English together, choose Hindi and English." },
  { id: "large-v3-turbo", title: "Best", size: "2.1 GB", body: `Most accurate for English and other languages. ${isWindows ? "Slow on a PC without a strong graphics card." : "Takes longer to download."}` },
  { id: "large-v3-turbo-hindi", title: "Hindi and English", size: "1.4 GB", body: `For meetings that mix the two. Many English words come out in Hindi letters.${isWindows ? " Slow on a PC without a strong graphics card." : ""}` },
];

export function modelTitle(id: string | null): string {
  return MODEL_CHOICES.find((m) => m.id === id)?.title ?? "The speech model";
}

/** The model to offer to a computer that is too slow for this one. The Hindi model has none:
 * no smaller model writes both languages well. */
export function fasterModel(id: string | null): string | null {
  return id === "large-v3-turbo" ? "Balanced" : id === "small" ? "Fast" : null;
}

/** With more seconds of compute than this for one second of speech, Margin cannot keep up. */
export const SLOW = 1;

/** Said when this computer is too slow for the model, else null. */
export function slowText(model: string | null, computePerSec: number | null | undefined, device = DEVICE): string | null {
  if (computePerSec == null || computePerSec <= SLOW) return null;
  const faster = fasterModel(model);
  const text = `${modelTitle(model)} needs about ${computePerSec.toFixed(1)} minutes for each minute of speech on this ${device}.`;
  return faster ? `${text} ${faster} is faster.` : text;
}
