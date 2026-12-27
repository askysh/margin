import type { LocalModelState } from "./api";

/** The Hindi + English model (D81). It has no download, so its card says where it stands. */
export const HINGLISH = {
  id: "hinglish",
  title: "Hindi + English",
  size: "1.1 GB",
  body: "For calls mostly in Hindi. It writes everything in Devanagari, English words too. It has no download: choose the ggml-hinglish.bin file you have.",
};

/** What the Hindi + English line says and what its button does, for each state (D204). */
export function localModelLine(state: LocalModelState | undefined, inUse: boolean): { status: string; action: string; canUse: boolean } {
  switch (state) {
    case "ready":
      return { status: inUse ? "Ready. In use." : "Ready.", action: "Replace file…", canUse: !inUse };
    case "invalid":
      return { status: "This file is not a whole Hindi + English model. Choose it again.", action: "Choose file…", canUse: false };
    default:
      return { status: "Not added.", action: "Choose file…", canUse: false };
  }
}
