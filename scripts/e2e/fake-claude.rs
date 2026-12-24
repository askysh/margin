// Windows only: the stand-in `claude.exe` of the end-to-end pass (fake-claude.mjs builds it).
// It starts fake-claude.py, which is beside it, with the Python that python.txt names. The
// arguments, the input and the output go through.
use std::process::Command;

fn main() {
    let here = std::env::current_exe().expect("own path");
    let python = std::fs::read_to_string(here.with_file_name("python.txt")).expect("python.txt");
    let status = Command::new(python.trim())
        .args(["-I", "-X", "utf8"])
        .arg(here.with_file_name("fake-claude.py"))
        .args(std::env::args_os().skip(1))
        .status()
        .expect("start Python");
    std::process::exit(status.code().unwrap_or(1));
}
