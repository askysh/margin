// Puts the stand-in `claude` (fake-claude.py) at `bin`, for the end-to-end pass.
// macOS starts a script by its `#!` line. Windows does not, and Margin starts only a
// program there. So on Windows `bin` is a small program (fake-claude.rs) that starts the
// script with Python.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));

/** The path of Python itself. On Windows, `python` can be the launcher of the Python install
 * manager. In the environment of the sandbox it finds no Python and installs one, so ask it
 * for the path in the real environment. */
export function findPython() {
  if (process.platform !== "win32") return "/usr/bin/python3";
  return execFileSync("python", ["-I", "-c", "import sys; print(sys.executable)"], { encoding: "utf8" }).trim();
}

export function buildFakeClaude(bin) {
  const script = path.join(here, "fake-claude.py");
  if (process.platform !== "win32") {
    fs.copyFileSync(script, bin);
    fs.chmodSync(bin, 0o755);
    return;
  }
  const dir = path.dirname(bin);
  fs.copyFileSync(script, path.join(dir, "fake-claude.py"));
  fs.writeFileSync(path.join(dir, "python.txt"), findPython());
  compileStandIn(bin, "fake-claude.rs");
}

/** Build a stand-in program of this folder from its one Rust file. Windows only. */
export function compileStandIn(bin, source) {
  // rustc is not always on the PATH.
  const local = path.join(process.env.CARGO_HOME || path.join(os.homedir(), ".cargo"), "bin", "rustc.exe");
  execFileSync(fs.existsSync(local) ? local : "rustc", ["-o", bin, path.join(here, source)], { stdio: ["ignore", "pipe", "inherit"] });
}
