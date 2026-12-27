// The sample call on the front page. Without this script the page shows the finished call, so nothing is lost.
// Nothing here sends or stores anything.

const byId = (id) => document.getElementById(id);
const notes = byId("notes");

// The download button for this computer comes first and is the dark one.
if (/Windows/.test(navigator.userAgent)) {
  const [mac, windows] = ["mac", "windows"].map((os) => document.querySelector(`[data-os="${os}"]`));
  if (mac && windows) {
    mac.before(windows);
    mac.classList.remove("btn-main");
    windows.classList.add("btn-main");
  }
}

const copy = byId("copy");
if (copy && navigator.clipboard) {
  copy.hidden = false;
  copy.addEventListener("click", async () => {
    await navigator.clipboard.writeText(byId("brew").textContent);
    copy.textContent = "Copied";
    setTimeout(() => { copy.textContent = "Copy"; }, 1600);
  });
}

if (notes) {
  const SPEED = 5; // seconds of the call in one real second
  const END = 74;
  const OPEN = 27; // the page opens in the middle of the call, with something on the lines
  const [tape, state, clock, button] = [document.querySelector(".tape"), byId("tape-state"), byId("tape-time"), byId("tape-button")];
  const lines = [...byId("lines").children];
  const names = lines.map((li) => li.querySelector("b").textContent);
  // What the sample person types, and when in the call.
  const typed = notes.value.split("\n").map((text, k) => ({ text, at: [20, 27, 45, 66][k] }));
  let timer = null, now = 0, mine = false;

  const toFile = () => { byId("file-notes").textContent = notes.value.trim() || "- …"; };
  notes.addEventListener("input", () => { mine = true; toFile(); });
  // A click on the lines means "I write now", so the sample stops writing.
  notes.addEventListener("pointerdown", () => { if (timer && !mine) { mine = true; } });

  const show = () => {
    clock.textContent = `${Math.floor(now / 60)}:${String(Math.floor(now % 60)).padStart(2, "0")}`;
    for (const li of lines) {
      if (li.hidden && Number(li.dataset.at) <= now) {
        li.classList.add("new");
        li.hidden = false;
        requestAnimationFrame(() => requestAnimationFrame(() => li.classList.remove("new")));
      }
    }
    const list = byId("lines");
    list.scrollTop = list.scrollHeight;
    if (mine) return;
    const letters = (n) => Math.max(0, Math.floor((now - n.at) * 7));
    notes.value = typed.filter((n) => now >= n.at).map((n) => n.text.slice(0, letters(n))).join("\n");
    toFile();
  };
  const stop = () => {
    clearInterval(timer);
    timer = null;
    tape.classList.remove("live");
    state.textContent = "Transcript";
    button.textContent = "Play again";
    lines.forEach((li, k) => { li.querySelector("b").textContent = names[k]; });
  };
  const play = (from = 0) => {
    now = from;
    if (!mine) notes.value = "";
    lines.forEach((li) => {
      li.hidden = true;
      li.querySelector("b").textContent = li.dataset.who === "you" ? "You" : "Them";
    });
    tape.classList.add("live");
    state.textContent = "Live transcript";
    button.textContent = "Stop";
    timer = setInterval(() => {
      now += SPEED / 20;
      show();
      if (now >= END) stop();
    }, 50);
    show();
  };

  button.hidden = false;
  button.addEventListener("click", () => (timer ? stop() : play()));
  if (matchMedia("(prefers-reduced-motion: reduce)").matches) button.textContent = "Play the call";
  else play(OPEN);
}
