//! `margin --dev <cmd>`: headless checks of the core integration without the UI. Use
//! with `MARGIN_HOME=/some/tmp/dir` to stay away from your real data.
//!
//!   margin --dev models            download missing models, printing progress
//!   margin --dev process <wav>     queue a WAV (and its call stems) as a meeting and process it
//!                                  in-process, printing the time of each stage
//!   margin --dev live-replay <wav> [speed] [model]   run a WAV through the live sidecar
//!   margin --dev rolling <wav> [segment-secs] [out.md]   the rolling-transcription prototype
//!   margin --dev rolling-job <wav> [speed] [--off] [--untitled]   a recording with rolling
//!                                  transcription, from Start to Complete, with the time after Stop
//!   margin --dev audio <file> ...  what "Add a recording" says about each file. It adds nothing.
//!   margin --dev list              list meetings as JSON
//!   margin --dev rename <md> <label> <name> [--no-voice]
//!   margin --dev permissions       print permission state
//!   margin --dev login [on|off]    open at login: change it, and print what the switch shows
//!   margin --dev calls [--measure N]   Windows: the programs that use a microphone now, or
//!                                  the CPU time of N looks
//!   margin --dev ask [--meeting <md>] <question> [<follow-up> ...]   chat with Claude

use crate::{corecfg, library, models, permissions, speakers};
use std::path::PathBuf;

pub fn run(args: &[String]) -> i32 {
    match run_inner(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn run_inner(args: &[String]) -> Result<(), String> {
    let mut cfg = corecfg::load();
    // `serve` must look like a first launch to the UI, so only the other commands get a
    // config written up front.
    if !corecfg::exists() && args.first().map(String::as_str) != Some("serve") {
        corecfg::save(&mut cfg)?;
    }
    match args.first().map(String::as_str) {
        Some("models") => {
            for f in models::required(&cfg).into_iter().filter(|f| !f.installed) {
                eprintln!("downloading {} from {}", f.label, f.url);
                models::fetch(&f, &mut |p| {
                    if p.finished {
                        eprintln!("  done: {} bytes", p.downloaded);
                    }
                })?;
            }
            println!("{}", serde_json::to_string_pretty(&models::required(&cfg)).unwrap());
            Ok(())
        }
        Some("process") => {
            let wav = PathBuf::from(args.get(1).ok_or("usage: process <wav>")?);
            cfg.ensure_dirs().map_err(|e| e.to_string())?;
            // Queue a copy, as the recorder does, then drain the queue in this process.
            let copy = minutes_core::config::Config::minutes_dir().join("dev-input.wav");
            std::fs::copy(&wav, &copy).map_err(|e| e.to_string())?;
            // A call's `.voice.wav` / `.system.wav` stems go along, as after a real call.
            if let (Some(src), Some(dst)) = (minutes_core::capture::stem_paths_for(&wav), minutes_core::capture::stem_paths_for(&copy)) {
                if src.voice.exists() && src.system.exists() {
                    std::fs::copy(&src.voice, &dst.voice).map_err(|e| e.to_string())?;
                    std::fs::copy(&src.system, &dst.system).map_err(|e| e.to_string())?;
                    eprintln!("with stems");
                }
            }
            let job = minutes_core::jobs::queue_live_capture_with_recording_health(
                minutes_core::pid::CaptureMode::Meeting,
                args.get(2).cloned(),
                &copy,
                Some("dev harness note".into()),
                None,
                Some(chrono::Local::now()),
                Some(chrono::Local::now()),
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .map_err(|e| e.to_string())?;
            eprintln!("queued job {}", job.id);
            crate::hinttitle::settle(&job.id, &cfg);
            let t = std::time::Instant::now();
            minutes_core::jobs::process_pending_jobs(&crate::processing::worker_config(cfg), |j| {
                eprintln!("  {:>7.1}s {:?} {:?}", t.elapsed().as_secs_f32(), j.state, j.stage)
            })
            .map_err(|e| e.to_string())?;
            let done = minutes_core::jobs::load_job(&job.id);
            // The app removes what Whisper made up when a meeting is ready (D71, D90). The
            // harness does the same, so it measures what the app shows.
            if let Some(out) = done.as_ref().and_then(|j| j.output_path.clone()) {
                match crate::scrub::clean_file(std::path::Path::new(&out), done.as_ref().is_some_and(|j| j.title.is_none())) {
                    Ok(n) if n > 0 => eprintln!("removed {n} line(s) that Whisper made up"),
                    Ok(_) => {}
                    Err(error) => eprintln!("could not check for lines Whisper made up: {error}"),
                }
            }
            eprintln!("finished in {:.1}s", t.elapsed().as_secs_f32());
            println!("{}", serde_json::to_string_pretty(&done.map(|j| (j.state, j.output_path, j.error))).unwrap());
            Ok(())
        }
        Some("audio") => {
            let ffmpeg = minutes_core::ffmpeg::resolve_launchable_ffmpeg().is_ok();
            println!("ffmpeg: {ffmpeg}");
            for file in args[1..].iter().map(PathBuf::from) {
                let name = file.file_name().unwrap_or_default().to_string_lossy().to_string();
                match crate::audiofile::check(&file, &|| ffmpeg) {
                    Ok(p) => println!("{name}: ok, stored as {}, {:?} s, recorded {:?}", p.stored_as, p.secs, p.recorded_at.map(|t| t.to_rfc3339())),
                    Err(why) => println!("“{name}” {why}"),
                }
            }
            Ok(())
        }
        Some("live-replay") => live_replay(&mut cfg, &args[1..]),
        Some("rolling") => crate::rolling::bench(&cfg, &args[1..]),
        Some("rolling-job") => crate::rolling::measure_job(&cfg, &args[1..]),
        Some("queue") => {
            // What Stop does after capture: queue the audio with the notes draft and start
            // the worker child. A running app (or QA bridge) then finishes the job.
            let wav = PathBuf::from(args.get(1).ok_or("usage: queue <wav> [title] [notes-file]")?);
            cfg.ensure_dirs().map_err(|e| e.to_string())?;
            let current = minutes_core::pid::current_wav_path();
            std::fs::copy(&wav, &current).map_err(|e| e.to_string())?;
            let notes = match args.get(3) {
                Some(f) => std::fs::read_to_string(f).map_err(|e| e.to_string())?,
                None => String::new(),
            };
            let summary_notes: Vec<&str> =
                notes.lines().map(|l| l.trim().trim_start_matches(['-', '*']).trim()).filter(|l| !l.is_empty()).collect();
            let job = minutes_core::jobs::queue_live_capture_with_recording_health(
                minutes_core::pid::CaptureMode::Meeting,
                args.get(2).cloned(),
                &current,
                (!summary_notes.is_empty()).then(|| summary_notes.join("\n")),
                None,
                Some(chrono::Local::now() - chrono::Duration::seconds(40)),
                Some(chrono::Local::now()),
                None,
                None,
                crate::extras::summary_template_slug(),
                None,
                None,
                None,
            )
            .map_err(|e| e.to_string())?;
            crate::hinttitle::settle(&job.id, &cfg);
            if job.title.is_none() {
                crate::processing::mark_untitled(&job.id);
            }
            crate::processing::mark_for_cleaning(&job.id);
            crate::processing::save_draft(&job.id, &notes);
            crate::processing::spawn_worker();
            println!("{}", job.id);
            Ok(())
        }
        Some("summarize") => {
            let md = args.get(1).ok_or("usage: summarize <md> [claude|ollama]")?;
            let md = std::fs::canonicalize(md).map_err(|e| e.to_string())?.display().to_string();
            crate::extras::use_state_cwd();
            if let Some(engine) = args.get(2) {
                let mut s = corecfg::settings(&cfg);
                s.summary_engine = engine.clone();
                corecfg::apply(&mut cfg, &s)?;
                corecfg::save(&mut cfg)?;
            }
            let t = std::time::Instant::now();
            crate::commands::ops::summarize_meeting(md)?;
            eprintln!("summarized in {:.1}s", t.elapsed().as_secs_f32());
            Ok(())
        }
        Some("list") => {
            println!("{}", serde_json::to_string_pretty(&library::list()).unwrap());
            Ok(())
        }
        Some("read") => {
            let md = PathBuf::from(args.get(1).ok_or("usage: read <md>")?);
            println!("{}", serde_json::to_string_pretty(&library::read(&md)?).unwrap());
            Ok(())
        }
        Some("rename") => {
            let [_, md, label, name, ..] = args else { return Err("usage: rename <md> <label> <name>".into()) };
            let remember = !args.iter().any(|a| a == "--no-voice");
            let r = speakers::rename(&PathBuf::from(md), std::slice::from_ref(label), name, remember)?;
            println!("{}", serde_json::to_string_pretty(&r).unwrap());
            Ok(())
        }
        Some("reset") => {
            println!("{}", serde_json::to_string_pretty(&crate::reset::preview()).unwrap());
            let opts = crate::reset::ResetOptions {
                delete_meetings: args.iter().any(|a| a == "--meetings"),
                delete_models: args.iter().any(|a| a == "--models"),
                forget_voices: args.iter().any(|a| a == "--voices"),
            };
            let report = crate::reset::run(crate::recorder::recorder(), &opts)?;
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
            Ok(())
        }
        Some("serve") => {
            let port = args.get(1).and_then(|p| p.parse().ok()).unwrap_or(4545);
            crate::extras::use_state_cwd();
            crate::devserve::serve(port)
        }
        Some("preflight") => {
            // The device and capture-plan checks Start runs, without recording.
            let kind = if args.get(1).map(String::as_str) == Some("call") {
                crate::recorder::Kind::Call
            } else {
                crate::recorder::Kind::InPerson
            };
            let cfg = crate::recorder::session_config(kind);
            let intent = match kind {
                crate::recorder::Kind::Call => minutes_core::capture::RecordingIntent::Call,
                crate::recorder::Kind::InPerson => minutes_core::capture::RecordingIntent::Room,
            };
            let p = minutes_core::capture::preflight_recording(minutes_core::pid::CaptureMode::Meeting, Some(intent), false, &cfg)?;
            println!("{}", serde_json::to_string_pretty(&p).unwrap());
            Ok(())
        }
        Some("login") => {
            // With MARGIN_HOME set, Windows gets a `Run` value of its own (win.rs).
            match args.get(1).map(String::as_str) {
                Some("on") => crate::extras::set_open_at_login(true)?,
                Some("off") => crate::extras::set_open_at_login(false)?,
                None => {}
                Some(other) => return Err(format!("usage: login [on|off], not {other}")),
            }
            println!("{}", serde_json::to_string_pretty(&crate::extras::login_state()).unwrap());
            Ok(())
        }
        #[cfg(any(windows, target_os = "macos"))]
        Some("calls") => calls(&args[1..], &cfg.call_detection.apps),
        Some("ask") => ask(&args[1..]),
        Some("permissions") => {
            println!("{}", serde_json::to_string_pretty(&permissions::state()).unwrap());
            Ok(())
        }
        _ => Err("commands: models | process <wav> [title] | live-replay <wav> [speed] [model] | rolling <wav> [secs] [out.md] | list | read <md> | rename <md> <label> <name> | permissions".into()),
    }
}

/// `live-replay <wav> [speed] [model]`: feed a WAV through core's live-transcript sidecar
/// (the same thread that runs during a recording) at `speed` × real time, and print how
/// long it took and how many lines it wrote. The lines are in the live-transcript JSONL.
/// Research tool for docs/research/live-transcription.md.
fn live_replay(cfg: &mut minutes_core::config::Config, args: &[String]) -> Result<(), String> {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    let wav = PathBuf::from(args.first().ok_or("usage: live-replay <wav> [speed] [model]")?);
    let speed: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1.0);
    if let Some(model) = args.get(2) {
        cfg.live_transcript.model = model.clone();
    }
    cfg.ensure_dirs().map_err(|e| e.to_string())?;
    let jsonl = minutes_core::pid::live_transcript_jsonl_path();
    let _ = std::fs::write(&jsonl, b"");
    let samples: Vec<f32> = hound::WavReader::open(&wav)
        .map_err(|e| e.to_string())?
        .samples::<i16>()
        .map(|s| s.map(|s| s as f32 / 32768.0))
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let (tx, rx) = std::sync::mpsc::channel::<Vec<f32>>();
    let stop = Arc::new(AtomicBool::new(false));
    let sidecar = {
        let (cfg, stop) = (cfg.clone(), stop.clone());
        std::thread::spawn(move || minutes_core::live_transcript::run_sidecar_mpsc(rx, stop, &cfg, None))
    };
    let start = std::time::Instant::now();
    for (i, chunk) in samples.chunks(1600).enumerate() {
        tx.send(chunk.to_vec()).map_err(|e| e.to_string())?;
        let due = std::time::Duration::from_secs_f64((i + 1) as f64 * 0.1 / speed);
        if let Some(wait) = due.checked_sub(start.elapsed()) {
            std::thread::sleep(wait);
        }
    }
    let fed = start.elapsed();
    drop(tx);
    let _ = sidecar.join();
    let lines = std::fs::read_to_string(&jsonl).unwrap_or_default().lines().count();
    eprintln!(
        "audio {:.0}s fed in {:.1}s; sidecar done {:.1}s after the last sample; {lines} lines in {}",
        samples.len() as f64 / 16000.0,
        fed.as_secs_f64(),
        (start.elapsed() - fed).as_secs_f64(),
        jsonl.display()
    );
    Ok(())
}

/// `ask [--meeting <md>] <question> [<follow-up> ...]`: what the Ask panel does, with the
/// answer streamed to stderr and timings printed. Each extra argument is a follow-up.
fn ask(args: &[String]) -> Result<(), String> {
    let (meeting, questions) = match args {
        [flag, md, rest @ ..] if flag == "--meeting" => (Some(md.clone()), rest),
        rest => (None, rest),
    };
    if questions.is_empty() {
        return Err("usage: ask [--meeting <md>] <question> [<follow-up> ...]".into());
    }
    // (characters printed, time of first text, number of text updates)
    let shown = std::sync::Arc::new(std::sync::Mutex::new((0usize, None::<std::time::Instant>, 0usize)));
    let sink = shown.clone();
    crate::events::set_sink(Box::new(move |name, payload| {
        let text = payload["text"].as_str().unwrap_or_default();
        let mut s = sink.lock().unwrap();
        match name {
            "chat-delta" => {
                s.2 += 1;
                if text.len() < s.0 {
                    eprintln!("\n[preamble cleared]");
                    s.0 = 0;
                }
                eprint!("{}", &text[s.0..]);
                s.0 = text.len();
                if !text.is_empty() {
                    s.1.get_or_insert_with(std::time::Instant::now);
                }
            }
            "chat-activity" => eprintln!("[{text}]"),
            _ => {}
        }
    }));
    eprintln!("{}", serde_json::to_string(&crate::chat::readiness(crate::chat::About::of(meeting.as_deref(), None))).unwrap());
    for q in questions {
        *shown.lock().unwrap() = (0, None, 0);
        eprintln!("\n> {q}");
        let start = std::time::Instant::now();
        crate::chat::send(crate::chat::About::of(meeting.as_deref(), None), q)?;
        while crate::chat::load(crate::chat::About::of(meeting.as_deref(), None)).running {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let thread = crate::chat::load(crate::chat::About::of(meeting.as_deref(), None));
        let last = thread.messages.last().ok_or("no answer")?;
        let (_, first, updates) = *shown.lock().unwrap();
        let first_text = first.map(|t| (t - start).as_secs_f32());
        eprintln!("\n[first text after {:.1}s, {updates} text updates, done after {:.1}s]", first_text.unwrap_or(-1.0), start.elapsed().as_secs_f32());
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({
            "question": q, "answer": last.text, "sources": last.sources, "error": last.error, "session": thread.session_id,
        })).unwrap());
    }
    Ok(())
}

/// What the call detector sees (calldetect.rs), or what its looks cost. On macOS, `--all`
/// lists each process that Core Audio knows.
#[cfg(any(windows, target_os = "macos"))]
fn calls(args: &[String], more: &[String]) -> Result<(), String> {
    #[cfg(windows)]
    use crate::micwatch::{look, Reader};
    #[cfg(target_os = "macos")]
    use crate::micwatch_mac::{look, Reader};
    #[cfg(target_os = "macos")]
    if args.first().map(String::as_str) == Some("--all") {
        for process in crate::micwatch_mac::every_process()? {
            println!("{process}");
        }
        return Ok(());
    }
    if args.first().map(String::as_str) == Some("--measure") {
        let looks: u32 = args.get(1).and_then(|n| n.parse().ok()).unwrap_or(1000);
        // As the watcher looks, and as it does the first time a program has a microphone.
        let measure = |keep: bool| -> Result<f64, String> {
            let mut reader = Reader::default();
            let before = cpu_time();
            for _ in 0..looks {
                if !keep {
                    reader = Reader::default();
                }
                look(more, &mut reader)?;
            }
            Ok((cpu_time() - before).as_secs_f64() * 1000.0 / f64::from(looks))
        };
        let (each, new) = (measure(true)?, measure(false)?);
        println!("{}", serde_json::json!({ "looks": looks, "cpu_ms_each": each, "cpu_ms_new_program": new }));
        return Ok(());
    }
    let found = look(more, &mut Reader::default())?;
    let using: Vec<&str> = found.users.iter().map(|user| user.name()).collect();
    let read = if cfg!(windows) { "microphones" } else { "processes" };
    println!("{}", serde_json::json!({ read: found.read, "using": using }));
    Ok(())
}

/// The CPU time that this process used.
#[cfg(target_os = "macos")]
fn cpu_time() -> std::time::Duration {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: the value is written here.
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut time) };
    std::time::Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

/// The CPU time that this process used.
#[cfg(windows)]
fn cpu_time() -> std::time::Duration {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the four values are written here, and the handle of this process needs no close.
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) };
    let ticks = |time: FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    std::time::Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
}
