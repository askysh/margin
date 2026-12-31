# Open risks

This page lists every open risk, known cost and open measurement from
[DECISIONS.md](../DECISIONS.md) in one table. Each row gives the decision, the risk in one
sentence, and its state today. Read the page before you trust a measured claim in a
decision.

A new decision that has an open risk adds a row here. When a measurement settles a row,
change its state and name the date and the source. Do not delete the row.

Decisions D67 to D94 belong to pull request #25. DECISIONS.md has the ten that Margin took
from it: D67, D68, D73, D74, D76, D77, D78, D79, D93 and D94. Their open risks stand there,
not in this table.

The state column uses only what the decisions, the issue texts and the field logs say.
"Open" means that no later fact in the repository settles the line.

## Rolling transcription and the wait after Stop

| Decision | Risk or open measurement | State today |
|---|---|---|
| D47 | Not measured: GPU, battery and heat during a real call, with the live transcript running at the same time. | Partly measured on a replay in D52. Real calls (Margin 0.0.11, 19 to 29 November 2026) show the cost: one second of stem audio took 0.54 to 0.93 s of compute, and one Whisper call grew from about 3 s to 6 to 12 s. Not measured as battery or heat on a real call. D95 keeps the thread going for the whole meeting, so the heat and battery cost of a thread that is always behind is the same open measurement. |
| D47 | The thread stops for the rest of the meeting when it is 8 minutes behind, to protect the capture. | Replaced by D95. The fact behind it was wrong: the thread only reads the capture files, so a thread that is behind does not put the capture at more risk. Rolling stopped in 7 of 9 calls of 30 minutes or more (issue #27). The thread now keeps going, and stops only for a real failure. |
| D49 | If core changes its chunker, Margin's copy cuts in the wrong place. A test guards this. | Replaced by D102. Core v0.34 accepts a piece only at decode-group cuts. Margin now asks core's `DecodePlan` for the cuts and has no copy of the chunker. Tests run core's `matches_span` on Margin's pieces. |
| D49 | Two cuts are not reset points of the chunker. The quietest-100 ms fallback can move the chunks near it. | Changed by D102. The cut of D49 is gone. A full window with no cut at all still gives a quiet-window piece, which core rejects (see the D102 rows below). |
| D49 | Margin keeps its own copy of the chunker rules until core makes a cut helper public (UPSTREAM-PATCHES.md #16). | Partly settled by D102. Margin uses core's public `DecodePlan` and has no chunker copy. It still copies the group target, because `meeting_group_target` is `pub(crate)`. A test reads core's source. |
| D52 | "Turbo keeps up": 298 s of compute for 660 s with Best. | Measured wrong in daily use. D95 builds on this and no longer needs it to be true. The number came from 11 minutes of one call, replayed, on a debug build, with the Whisper `small` live transcript. D56 then changed the live transcript to Apple Speech. No one measured again. Rolling gave up in 7 of 9 real calls of 30 minutes or more, and the wait after Stop was 13 to 104 minutes in those seven. |
| D52 | Not measured: the `base` live model on the Hindi and English call. | Open. |
| D52 | A slower Mac than the M4 can fall behind. | It happened on the M4 (MacBook Air, 16 GB) itself, and rolling stopped itself then. Since D95 the thread no longer stops for being behind, so a slower Mac leaves more work for the wait after Stop. Not measured on a real call. An idle M4 on AC power needs 442 s of compute for the first 480 s of one call (ratio 0.92). |
| D60 | Not measured on a real call: the redo of rolling pieces when the settings change. | Open. A title no longer makes pieces stale (D96). The log line "rolling transcription finished" counts `redone`. The field log of 25 November still has 28 "different transcription settings" rejections, and D96 explains them. Core v0.34 words this reason "different transcription settings or decode hints (title/context/calendar/vocabulary)". |
| D60 | A title typed in the last minute before Stop can still leave pieces that do not match. | Code changed in D96 for a title: it no longer makes pieces stale. A Settings change or a vocabulary change in the last minute can still leave pieces that do not match. The thread watches both files and does the pieces again only when it has time. Stop waits for at most one piece (20 s). |
| D95 | Not measured: the effect of rolling that never stops on the wait after Stop, in a real call. | Code changed in D95 and tested with injected audio. Not measured on a real call yet. Measure on battery, with the Apple Speech live transcript on, and write the numbers into D95. |
| D95 | Not measured: a lighter model for rolling, with Best for the final pass. | Open. Not done. Core takes a piece only when its settings match the final pass, and the model is one of the settings. So the pieces of a lighter model would need a core change. |
| D95 | The window does not show the rolling progress (`behind_secs`, `recorded_secs`, `stopped`). | Code changed on this branch: the live view and the chip tooltip say when the thread is behind or stopped (`facts.ts`). Not seen on a real call. D95 itself still says that the window does not show it, so the text of D95 is old on this point. |
| D96 | A title typed after the first piece started does not name the file. The file name comes from the title at that moment, or from core's fallback when there was none. The later title is only in the frontmatter. | Open. Known cost. A rename of the file needs a core call that can race with processing. |
| D96 | A title that is cleared after the first piece started does not clear the meeting's title. | Open. Known cost. |
| D96 | The final pass hints have no words of a title that is typed later. | Measured as small in one 8-minute test (826 against 823 words). Not measured on a longer call. |
| D97 | After Stop, nothing told macOS that the worker is busy (issue #28). A closed lid or an idle Mac sleeps, and the worker stops with it. | Measured with `pmset -g log` on Margin 0.0.11. Asleep during a job: 25 min of 69, 4 min of 57, and 63 min of 106. The power log starts on 23 November, so earlier jobs cannot be checked. Windows has the same gap. See the issue "Sleep". Code changed in D97: the worker holds an assertion, so idle sleep stops. Not tested: a real worker on a real job, and a real sleep. The processing view now says that Margin keeps the Mac awake. |
| D55 | The cause of the worker stop 10 s after a Quit is not known. | Open. D100 adds an end line to the worker's log ("processing worker finished") and a panic hook, so a later case shows whether the worker ended on its own. Not tried on a real Quit. D55 asks core to resume a retry. The minutes-core pull request 1346 does this in v0.34, and Margin pins v0.34.2 since D102. Not tested in Margin. |
| D97 | A closed lid, the Apple menu, a low battery and a thermal emergency still sleep the Mac, with the assertion held. | Known cost. Apple's header and QA1340 say so. The processing view says "Margin keeps your Mac awake until this is done. Closing the lid pauses it." It gives no estimate of the wait (issue #28 asked for one). Not seen on a real job. |
| D97 | Not known: that the OS drops the assertion or the execution state when the process crashes or is killed. | One observation on macOS: after `kill -9` of a test process, `pmset -g assertions` did not list it. No document found. Windows: not tested. |
| D97 | The Windows code (`SetThreadExecutionState`) is not checked with `powercfg /requests`. | Open. It compiles, and its unit test passes on Windows (2026-12-24). |
| D97 | Not measured: the effect of the assertion on battery use and heat during a long job. | Open. |
| D98 | Seconds asleep come from a gap between two clocks, checked every 5 s. A wall clock that is set forward counts as sleep. A gap under 2 s is ignored. | Open. Not compared with `pmset -g log` on a real sleep. |
| D98 | Windows records no seconds asleep (`null`), and no thermal state. The power source is recorded since D144. | Open. Rust's `Instant` counts sleep there, so the same method does not work. |
| D98 | The facts keep the engine that the config asks for, not the engine that core used. | Open. Core's `effective_batch_engine` is not public in the pin. |
| D98 | Not run: the worker on a real job (the stage times, the sleep watch and the two core events were tested with injected clocks and a local subscriber only). | Open. The processing view, the meeting's Details and "Copy diagnostics" read these facts. They were not seen with facts of a real job. |
| D98 | The facts files are never pruned. Reset removes them. | Known cost. They are small and hold no title. |
| D102 | The model stays in memory for the whole meeting after the first piece starts (about 1.6 GB for large-v3-turbo). Before, it was in memory only while a piece ran. | Measured on 2026-12-24 (D114): the app holds about 0.6 GB with the small live model, and about 1.7 to 2.3 GB once the large model loads. Since D114 it gives the model up when the worker wants it. It still keeps the model while a recording runs. |
| D102 | On a sparse stem, one piece can be up to 600 s. A full window with no cut gives a piece that core rejects, and core transcribes that range after Stop. | Gone since D145: core says where a piece ends, and no window is full. |
| D102 | The job's checkpoint file (`<jobs>/<id>.checkpoint.json`, with transcript lines) stays on disk after a Failed or NeedsReview job, until the job's audio is removed. Margin has no step that removes it. | Open. From upstream (v0.34.0). Not tested in Margin. |
| D102 | Not measured on v0.34.2: the speed and the wait after Stop on real Hindi and English audio. | Open. Measured on 2026-11-30 on a synthetic call of 8 minutes in Hindi and English (D102): core accepted 6 of 6 pieces, and the wait from Stop to the transcript was 25 s against 60 s for 0.0.11. Synthetic voices are clean speech. On 8 minutes of a real call, a reviewer measured v0.34.1: 91 chunks became 75 calls, and the timing was the same as the pin. |
| D102 | With decode groups, Whisper detects one language for each group. On audio that mixes Hindi and English sentences, more Hindi comes out as English text or in Latin letters. | Open. Measured on the synthetic call of D102: 19 lines with Devanagari text against 37 for 0.0.11. Not checked on a real call. |
| D102 | A meeting that used rolling pieces no longer has exactly the words of a normal run. | Open. The e2e pass measures 185 of 188 words the same on a synthetic call. At 209265f it was 69 of 69 on a shorter call. |
| D102 | Echo suppression is on by default in core (`transcription.cross_source_echo_suppression`). Not tested on a real call without headphones. | Open. From upstream (v0.33.2). Margin does not set the key. |
| D105 | Not tested with a real calendar or a signed build. The time after Stop on real meetings is not measured. | Open. Tested with a fake calendar and synthetic speech on 2026-12-24. |
| D105 | An event or an attendee that is added after Start is not in the meeting (D118). | Open. Known cost. |
| D114 | Peak memory and the wait were measured with synthetic speech, a simulated capture and the headless developer bridge (no window). Not measured on a real call, on battery or with a signed build. | Open. Measured on 2026-12-24 on a MacBook Air M4 (D114). |
| D114 | A new recording gets no rolling pieces while the worker transcribes the last meeting. After a long meeting, the new one falls behind, and more audio is left at its Stop. | Open. Known cost. |
| D114 | Two copies can still load: a `margin --dev` command that transcribes in its own process, the Minutes app or CLI (they do not take Margin's lock), a lock file that cannot be opened, or an app that hangs with the model for 25 minutes (the worker then goes on), and a worker of an older version that still runs after an update. | Open. Known. |
| D114 | A piece that runs longer than 20 s at Stop is not waited for. The worker does its audio again after it gets the lock. | Closed by D146. Seen on an M4 on battery. The piece now goes to the job when it ends. |
| D114 | The model lock is not compiled or run on Windows. | Open. |

## Live checks while recording, and the logs

| Decision | Risk or open measurement | State today |
|---|---|---|
| D99 | Not run on a real call: the alert for a silent other side, and the alert for files that do not grow. The tests use a fake clock, injected file sizes and injected levels. | Open. |
| D99 | The level of a stem file may not match the level that core's helper reports. The scale is the same on paper (`min(100, rms * 2000)`), and nobody compared the two on one call. | Open. |
| D99 | A false alarm: the other people are muted while you present, or you wait alone in a call. The text says "if they are speaking". | Known cost. |
| D99 | The check shows a stall. It does not repair it. Core's mixer pairs the sources by chunk count (REC-4), and the late source can stay out of step after a stall. | Open. It needs a patch in core. |
| D99 | Not seen on screen: the notification for a recording that ended by itself, and the window that comes forward. | Open. The code is in `recorder.rs`, and a test covers the text of the notification. |
| D99 | The notice on a meeting covers the kinds and codes that core's source has at the pinned tag. A new code gives no notice. | Known cost. |
| D100 | Not seen in the app: a click on the failure notification (`open-job`), and Dismiss on a failed job. | Open. The code is in `processing.rs`, `notify.rs` and `App.tsx`. |
| D100 | Not tried: a worker that panics or is killed, to see the end line and the panic line in `margin.log`. | Open. A test covers the panic hook. |
| D100 | Not tried: the rotation of `margin.log` with a real 5 MB file, and a worker that runs during the rotation. | Open. The rotation has a test on a temporary folder. |
| D100 | The two INFO lines for each Whisper chunk stay in `margin.log`. Core writes them, and no filter hides only these. | Known cost. |
| D100 | `events.jsonl`, `live-transcript.jsonl` and the job archive still hold titles and notes (DATA-7). | Open. Not part of this change. |

## minutes-core

| Decision | Risk or open measurement | State today |
|---|---|---|
| D46 | One patch in a fork, rebased for each core release. | Replaced by D48. Core merged the patch as PR #1316, and Margin pins upstream by commit. |
| D48 | The pin is a commit of upstream `main`, not a tag. | Settled. The pin is the tag v0.34.2 since D102. The pin moves only with `scripts/bump-upstream.sh`. The steps are in [development.md](development.md). |
| D54 | Not measured on Margin's audio: `name_correction`, `diarization.model = "community-1"` and `diarization.embedding_model = "cam++-lm"`. | `community-1` was measured on 2026-12-27, and Margin uses it (D149). `cam++-lm` was measured on the same call and is no better than the old model. `name_correction` is open. |
| D56 | Margin keeps a Swift helper until core allows Apple Speech during a recording. | Open. The helper builds with Xcode 26 or later. |
| D64 | The workflow token opens the pull request, so `ci.yml` waits for a person to approve it. | Open. A GitHub App token would need a new secret, so it is left to the owner. |
| D64 | Not known: the end-to-end pass works on a GitHub runner (speech models, macOS voices). | Known now: the e2e setup failed on pull request #24. Not recorded in D64. |
| D143 | The move to core v0.46 was tested with synthetic speech and fake devices only. No real call, no real Bluetooth headset and no Mac was tried. | Open. A Mac passed all tests and the end-to-end pass on 2026-12-28, with fake devices. No recording with real devices was made with core 0.46. |
| D143 | The new lock also moves Tauri from 2.12 to 2.13 with its window crates. The windows, the chip and the menu bar were not looked at after it. | Open. |
| D143 | While core brings late audio to its meeting, a move, a summary and Ask wait for it. With the meetings folder on another disk this is a copy, so the wait can be long. | Known cost. It protects the file, and it happens only after a fault. |
| D144 | The limits for "one voice" come from synthetic voices. Real voices on a call can be more alike, or one voice can sound different from one meeting to the next. | Open. A limit that is too strict costs a name. It does not make a wrong voice. |
| D144 | Not tried on a real library, on a Mac, on a real battery, or with audio that is really only in iCloud or OneDrive. | Open. |
| D144 | While the saved voices are made again, new meetings do not name these people. | Known cost. |
| D145 | With *Transcribe during the meeting* off, core hears the whole recording after Stop to find the speech. 0.0.15 did not. | Known cost. |
| D145 | The new cuts were compared on synthetic speech only. | Open. |
| D145 | Core can put English and Hindi in one piece, and the model then writes the English part in Hindi letters. On synthetic speech with both languages this gave 7.8 % wrong words. Cuts by loudness gave none, and *English* as the language gave 8.8 %. | Open. No fix in 0.0.16. |
| D145 | An answer of one word can come out as only "।", the full stop of Hindi. | Open. No fix in 0.0.16. |
| D148 | Where the engine takes two people for one, their lines can join. | Known cost. 0.4 % of the lines in synthetic meetings, 3 of 989 in a real call. |
| D149 | The new speaker model was measured on one real call and on synthetic speech, on Windows. | Partly measured on a Mac on 2026-12-28 (Air M4, hot, other work beside it). A real call of 84 minutes took 294 s for the speakers, and 97 s with the old model. The peak memory was 1.7 GB with both. In a synthetic meeting of four people, 92.8 % of the words had the right voice, and 100 % with the old model. |
| D149 | The new speaker model recognized 8 of 10 synthetic people by a saved voice, and the old one 9. No name was wrong. | Known cost. The user names the person once more. |
| D149 | When the new model does not work on a computer, Margin stays with the old one and saves no voice there. The log says it, and each start tries again. | Known. Not seen. |
| D149 | A call of more than two hours has only *You* and *Them*. A computer more than about three times slower than the test laptop can reach the limit of 15 minutes with a call of two hours. | Known limit of core, also in 0.0.15. The times on a slow computer are calculated. |
| D149 | The files come from a copy by another person on Hugging Face. If that page goes away, a new user gets no speakers. | Open. Margin can host the files, as it does for Hindi. |

## The recording chip, the window and onboarding

| Decision | Risk or open measurement | State today |
|---|---|---|
| D35 | No microphone level meter in onboarding. "Add later." | Open. The meter shows only after `microphone == granted`. |
| D53 | The chip does not show over a full-screen app. D53 says "This needs a decision." | Open. The code still uses `FullScreenAuxiliary` only. |
| D53 | Not checked: VoiceOver, reduced motion, a second display and a real call app. | Open. |
| D54 | Screen-share hiding: not checked for the recording chip, macOS 14 and 15, and a real call app. | Open. |

## Folders and Claude accounts

| Decision | Risk or open measurement | State today |
|---|---|---|
| D107 | Not tested: a real sign-in. The tests use a stand-in for `claude`. The names `email`, `orgId` and `orgName` in `claude auth status --json` are not in the documentation of Claude Code. A sign-in with no `email` stops with a message. | Open. Check with two real accounts, on macOS and on Windows. |
| D107 | Not tested: the rules with a real calendar. `calendar-margin.swift` compiles on macOS 26 (25 December 2026). No test reads a calendar with it. | Open. Try an invite from each folder on a Mac. |
| D107 | A stop of a running summary on a Mac finds the child processes with `pgrep`, because core gives `claude` its own process group. | Tested with the stand-in on macOS 26 (GitHub runner, 24 December 2026, both wall suites five times). Not tested with the real `claude`. |
| D107 | The limit to one folder is the restricted mode and the permission system of Claude Code (D27), not the operating system. A bug there could let a run read more. | Known. The run has no write tool and no shell. `sandbox-exec` on macOS could add a second limit. |
| D107 | The first folder is refused while a summary is written or a job waits. A summary from before the wall could still send its next part. | Closed. `the_first_folder_stops_a_summary_that_still_sends` in `tests/wall_attacks.rs`. |
| D107 | The account is checked before each part of a summary and before each question in Ask. A sign-in that changes in the time between the check and the start of `claude` (well under a second) is not seen. | Open. The CLI has no way to say "run only as this account". |
| D107 | One answer in Ask can take minutes, and `claude` reads its sign-in itself. If the user signs in with another account in that config folder during the answer, the rest can go to the new account. | Open. Margin cannot see it inside a run. |
| D107 | Ollama on this computer can be something else behind the same address, such as a tunnel or a proxy program that sends the text on. Margin checks the address, the proxy variables and what Ollama says about the model. | Known. |
| D107 | A folder with an account may use an Ollama on another computer, or a cloud model of Ollama, if the user set that. | Known. Settings names a cloud model. An address on another computer is only in `config.toml`. |
| D107 | With folders, `[hooks] post_record` and core's knowledge base do not run. | Known cost. Only a hand-edited config has them. |
| D107 | Not tested: a second start of the app on a Mac, and an update that starts the new Margin while the old one ends. The new one waits up to 5 s for the lock. | Partly settled. On Windows a second start shows the first window, a start at login stays quiet, and a killed Margin frees the lock (24 December 2026, debug build). |
| D107 | A disk with no file locks (some network drives) has only the locks inside one process. | Known. The data folder is on the local disk by default. |
| D107 | A rule can be wrong: core matches a recording to an event by time. A private call during a work meeting can go to the work folder, and its summary then goes to that account. | Known. Two events of two folders at the same time give Not sorted. One event does not. A move stops the summary, but it cannot take back what was sent. |
| D107 | A meeting that was in a folder when Claude read it stays in the history of that account, on this computer and at Anthropic. | Known. A move ends the Ask conversations of the folder, so Margin does not send it again. |
| D107 | Your name, the vocabulary and the summary instructions from Settings are the same for every account. | Known. They hold no meeting text. |
| D107 | The folders and the wall are on one computer. Someone who deletes both `folders.json` and `state/wall` opens it again. A second computer with the same synced folder has no wall until its first folder. An older Margin version ignores the wall. | Known. |
| D107 | With folders, or with Claude not chosen for summaries, core no longer asks Claude who a speaker is. | Known cost. |
| D107 | The saved voices are one list for all folders. A voice match can write the name of a person from one folder into a meeting of another folder, and the account of that folder then reads the name. | Known. The name is there because Margin heard that voice in the meeting. A wrong match gives a wrong name. |
| D107 | The start of the recording chooses between two events with one title, for *Sort them now*. | Tested with made-up events. Not tested with a real calendar. |
| D107 | *Delete folder* leaves files that Margin does not list, such as the `.trash` of Obsidian, in the directory. A new folder with that name takes them. | Known. It starts with No Claude. |
| D107 | A folder in the meetings folder that has other notes in it, for example in an Obsidian vault: Ask can read those notes too. | Known. A folder starts with No Claude. |
| D107 | A step back to 0.0.12 removes the wall. An older version does not know folders, *Hidden* or restricted meetings, so its Ask and its summaries can send any meeting to the one Claude account that it uses. | Known. Nothing in this version can change the older one. The changelog says it: do not use Ask or summaries there. |
| D132 | When Margin ends while it writes a summary, that summary does not start again by itself. | Known cost. *Summarize* in the meeting writes it. |
| D133 | What Claude read before the first *Hide* stays read. | Known. No program can take it back. |
| D133 | The first folder and the first *Hide* are still refused beside a worker of an older version, or with an edited config that starts another agent program. | Known, by choice. It ends with the job. |
| D134 | Not tested: a real disk that is full or disconnected. The tests move the folder and block the target. | Open. |

## Added recordings

| Decision | Risk or open measurement | State today |
|---|---|---|
| D108 | The Opus decoder (`ropus`) is young and has one author. | Open. Its version is in the lock. The tests compare the sound, and damaged packets did not stop it. |
| D108 | A voice note was not tried from a real messaging app. | Open. The test files come from libopus and from macOS. |
| D108 | On Windows, Symphonia decodes the compressed files. Upstream issue 21 says that its AAC decoder can make Whisper repeat text on non-English audio. | Open. English speech gave the right words on Windows (25 December 2026). Other languages were not tried. macOS uses Apple's decoder. |
| D108 | Speaker separation gave one speaker for a 36 s talk of two made voices after AAC, and two for the WAV. | Open. Core's clustering, one sample. A 4 min AAC file gave two. |
| D115 | DirectML's license says that the software can collect data for Microsoft. | Open. Not measured. Windows only. |
| D108 | Not tested: a real iPhone and Android phone, a real cloud service with files that are not downloaded, and the drop in the real window. | Open. On Windows a cloud file with no service behind it was tried (25 December 2026). |
| D108 | A phone file that was only in the cloud when the folder was turned on, and that got a new time later, is named in Settings and not added. | Known cost. Margin cannot compare it without a download. |
| D108 | A cloud service that never ends a download holds the add of that file, and every add and Reset after it. | Open. Only a read in its own thread could have a time limit. |
| D108 | A voice note in Opus that lost more than 60 s in one place is added with no message, and the later words have earlier times. | Open. Every sound that is there is kept. |
| D108 | The decoders were tried with made-up damage in m4a, raw AAC, WAV, mp3 and Ogg Opus. A damaged Vorbis file was not tried. | Open. |
| D108 | The audio of a meeting that was renamed or moved in another app, and of the time before a Reset, stays for ever, whatever *Keep audio* says. | Known cost. No record says whose file it is. |
| D108 | An m4a in parts that has no length in its header can lose sound with no message. | Open. The length of each part would need a read of every part. |
| D108 | Core can still write over a sound file that appears between the last stage of a job and its end. | Open. It is a moment of less than a second. UPSTREAM-PATCHES.md #34 closes it. |
| D108 | Two people in a recording under 3 minutes become a Note. | Known cost. *Turn into a meeting* makes the meeting. |

## Windows

| Decision | Risk or open measurement | State today |
|---|---|---|
| D61 | Not known: how Windows records the other people on a call. Core's `core-audio-tap` backend is for macOS only. | Settled by D104: WASAPI loopback. |
| D62 | Not tested: a real microphone, a release build, a PC that never had the build tools, Ask, summaries and the tray. | Partly settled. D63 records that a real microphone works. D62 has no note that says so. The rest is open. |
| D63 | Not known: if an update from the Store resets the microphone answer. | Open. |
| D63 | Not measured: a mostly Hindi meeting, the live transcript on the GPU, a second PC, and a PC with no `vulkan-1.dll`. | Open. |
| D65 | The installer has no code signing certificate, and SmartScreen warns. | Open. A certificate is a later decision. |
| D66 | Not tested: an update from GitHub over HTTPS, and the Windows jobs on a runner. | Open. |
| D66 | A release with no Windows entry in `latest.json` shows an error in Settings → About and updates on Windows. | Known cost. Check the draft before you publish. |
| D104 | minutes-core is pinned to a commit of `askysh/minutes`. A bump to an upstream ref without its changes takes them away. | Open until upstream has them all. Check each bump. |
| D104 | A call recording has all the sound of the PC, not only the call. | Known cost. |
| D117 | Not run on a real device: the warning for a side that is not recorded, and the missing parts of a real recording. | Open. Tested with recordings that the pinned core made with fake devices. |
| D117 | On macOS Margin cannot say that the other side is lost: core gives no sign (UPSTREAM-PATCHES.md #29). | Settled by the pin of 2026-12-25 (D104): core writes the lines on macOS too. Not run on a Mac. |
| D117 | Not run: the times of lost parts after a real sleep. | Open. Tested with a fake clock. |
| D117 | A meeting with no job record, such as one from before a Reset, gets no line about a missing side. | Known cost. No record says that Margin made the recording. |
| D107 | Core can need more than 2 minutes to move the audio beside the meeting, for example to a slow network drive. The meeting then goes to its folder without its audio. | Known. The audio stays where core puts it. |
| D107 | A line of the notes that was deleted in another app while a job ran can come back at the end of the notes. | Known cost. Both notes stay. |
| D117 | A microphone with a noise gate can give exact zeros while you are silent, and then gets a warning that is not needed. | Settled by D138 (2026-12-25): a real call showed 216 false parts. |
| D138 | A microphone that sends exact zeros and no error in the middle of a call gets no warning. | Known cost. The check of its level 30 s after Start stays. |
| D139 | One icon in the Dock after "Restart to update" was not seen on a real Dock. The first update that shows it is the one after 0.0.15. | Open. |
| D138 | A recording that is only in the cloud was tried with a slow answer, not with a real download from iCloud or OneDrive. | Open. |
| D104 | Windows does not suggest recording when a call starts. | Settled by D119 (2026-12-25). Not tried with a real call program, see D119. |
| D104 | The end-to-end pass on Windows does not check that a saved voice gets its name in the next meeting. Core's speaker model does not tell the two Windows voices apart. | Open. Check it with two real people. |
| D104 | Not measured: a real call in Teams, Zoom or a browser, and the You / Them guess on real speech. | Open. |
| D104 | Without headphones, a short word that you say at the same moment as the other person, and as loud as the echo, can leave your side of the transcript. | Known limit. Measure it on more calls. |
| D104 | The limits for a jump over speech and for an echo come from two real calls and from test audio. | Open. Compare them on more calls. |
| D104 | An output that wakes up about 270 ms late each time loses 100 ms of each reply. | Open. Windows only. |
| D104 | An output that settles at 160 to 200 ms late stays about 290 ms from its true place. | Open. Windows only. |
| D104 | On macOS, a first microphone that starts slowly can be up to 50 ms from its true place for the whole call. | Open. The fix of 2026-12-26 is for Windows. |
| D104 | On Windows, the longest recording of 8 hours counts the sleep of the computer. A recording with a long sleep ends sooner. | Open. Read in the code of core, not tested. |
| D104 | Not tested with real devices: the 21 commits of the pin of 2026-12-26 (`d5d083ef`). | Open. Core tests them with fake devices and a fake clock. |
| D141 | An in-person recording ends when its only microphone is away for longer than *Stop after silence*. A microphone that comes back later is not recorded. | Known cost. The warnings show before the stop. |
| D142 | The warning before a silent recording stops was not seen on a real desktop, and no real recording was silent until its stop. | Open. Tested with the guard of the pinned core and with its messages. |
| D142 | Windows can keep the notification back, for example with *Do not disturb*. | Known cost, as in D119. The stop itself brings the window back. |
| D137 | *Hindi and English* was tried on one real call, by reading. | Open. |
| D119 | Not tested: a real sign-in starts Margin with no window, for the installer and for the Store package. The `Run` value, the startup task and `--at-login` were tried each on its own (2026-12-25). | Open. |
| D119 | Margin reads *turned off in Task Manager* from `StartupApproved`, which Microsoft does not document. | Known cost. If Windows changes it, the switch of the installer build shows on. |
| D119 | Not measured: the call suggestion with a real call in Teams, Zoom, FaceTime, another call program or a browser, on either system. Windows was tried with a test program that opens the microphone. macOS was tried with a fake list and one read with no program in a call. | Open. |
| D119 | Some bundle ids of call programs and browsers are from memory and public reports, not from a Mac that has them: Zoom, Teams, Webex, Discord, Signal, Telegram, Skype, RingCentral, GoTo and most browsers. | Open. `margin --dev calls --all` during a call shows the real id. |
| D119 | macOS names the program of a helper such as Safari's with a function that is not public. A macOS update can change it. | Known cost. Without it, a WebKit process counts as a browser. |
| D119 | Not tested: that FaceTime records in `avconferenced`, and that the process list of Core Audio follows a microphone that a program opens and closes. | Open. A real call shows both. |
| D119 | A call program that keeps the microphone open with no call asks as if a call started. A program that closes the microphone for 2 minutes with no recording asks again. A new call in the same program within 2 minutes gets no question. | Known cost. Open until it is seen with real programs. |
| D119 | A browser tab or a call window that holds the microphone after a call keeps a silent call recording for about an hour more than the chosen limit. In a room with noise, only core's 8 hours end a recording. | Known cost. |
| D119 | Windows can keep the notification back, for example with *Do not disturb*. With the window hidden, nothing else asks. | Known cost. In the test of 2026-12-25 no banner showed on screen, and the cause was not checked. |
| D119 | Not tried: the chip on a second monitor, at another scale, with virtual desktops, with Narrator and over a real call program. | Open. A unit test covers the place at 150 %. |
| D119 | A program that takes the screen in exclusive mode can cover the chip. | Known cost. Not tried. |
| D130 | A different call that starts in the first 10 minutes of a meeting that the calendar offered gets no suggestion. | Known cost. |
| D130 | A person who only listens for more than an hour, while the call side is lost, has a recording that ends by itself after the limit for silence. | Known cost. It has no sound, and the warning shows. |
| D119 | The chip takes no keyboard, so Tab, the arrow keys and Escape do not reach it. | Known cost. Ctrl+Alt+Shift+R stops the recording. |

## Claude reads a folder (MCP)

| Decision | Risk or open measurement | State today |
|---|---|---|
| D113 | Not tested: a real Claude Code and a real Claude Desktop. The tests use a stand-in for `claude`, made-up config files and the MCP Inspector. | Open. The owner's three steps check it. |
| D113 | The folders limit this server, not the computer. A program that runs as you, such as a Claude Code session that may run commands or read files, can read the meeting files itself, or start the server with an id that it found. | Known. |
| D113 | Margin cannot see which account Claude Desktop uses. Whoever is signed in there can read the folder. | Known. The window says so, and the user confirms. |
| D113 | With Claude Code, a later sign-in with another account is seen only in the field `oauthAccount` of `.claude.json`, which is not documented. If a new version of Claude Code drops it, the new account can read the folder. | Open. |
| D113 | A copy of the entry is found only in the Claude Code configs that Margin knows: the default one, `~/.claude-*`, and the ones of folders and Settings. A copy in another config folder, in a project's `.mcp.json`, in a plugin or in another MCP program is not found. | Known. |
| D113 | The text of a meeting is what people said, and it can hold instructions to Claude. The server cannot change anything, but the Claude session can have tools that can. | Known. The server tells Claude not to follow such text. |
| D113 | What Claude read stays in the history of that program and account, on this computer and at Anthropic. *Disconnect* does not take it back. | Known. |
| D113 | On a Mac, a meetings folder in Documents, Desktop or iCloud Drive can make macOS ask for access for the Claude program that started the server. | Open. Not seen yet. |
| D113 | Claude Code can pass `CLAUDE_CONFIG_DIR` to the server. The server refuses another folder when it sees one. It is not known if Claude Code passes it. | Open. |
| D113 | Windows: the path of the Claude Desktop config of its Store version was not tested. | Open. The server, the entries and the hard-link check are tested there with a stand-in (24 December 2026, debug build). |
| D113 | Claude Desktop can save its settings between Margin's last look at the file and the rename. That save is lost. | Known. The window is short, because Margin looks right before the rename. It was not measured. Quit Claude Desktop first to be sure. |
| D113 | An old copy of the whole Margin folder brings back old connections, because it also has the old list of dead ids. | Known. `folders.json` alone does not. |
| D113 | A meeting that gets `sensitivity: restricted` while Claude reads it, or after that, was already sent. Without folders, a meeting that core transcribes again can go to Claude for its speaker names. | Known. |
| D113 | The Microsoft Store build shows no *Connect Claude* button. It needs an app execution alias, which is not tested. | Open. |
| D113 | An old `minutes` entry is found only in the Claude Code configs and Claude Desktop, by its name or its command. | Known. |

## Home, search and the Trash

| Decision | Risk or open measurement | State today |
|---|---|---|
| D120 | Not measured: the time of a search with a date on a large library. "may" and "march" read each meeting file one more time. | Open. Not measured. |
| D122 | A meeting in the Trash that has a failed job keeps its title, its calendar event and its notes in that record. | Known cost. *Try again* needs them. |
| D122 | A meeting that an older Margin put in the Trash keeps its names in the job record. So does a file that you delete outside Margin. | Known cost. |
| D122 | An Ask answer that quotes a meeting but neither cites it nor names it stays. A title of one word is not looked for in Ask. | Known cost. |
| D123 | Not tested: the events on the start page with a real calendar on a Mac. | Open. |
| D140 | Not tested: a click on the logo in the real window of a Mac, where it is in the strip that moves the window. | Open. The code of Tauri does not drag from a button. |

## Small polish

| Decision | Risk or open measurement | State today |
|---|---|---|
| D125 | Not tested: a paste into real mail, chat and document programs, on a Mac and on Windows. | Open. |
| D126 | Not tested: the zoom of the real window on a Mac and on Windows. The pass zooms the page as a browser does. | Open. |
| D127 | Not tested: the sound at another speed on a real recording. | Open. |
| D128 | A word at the end of a long list can miss the 8 hints of core. | Known cost. The box says to keep the list short. |

## The logo

| Decision | Risk or open measurement | State today |
|---|---|---|
| D103 | Not tested: the red dot of a recording in the real menu bar, and the tray icons for each display scale on a Windows PC. | Open. |
| D106 | Not measured: the number of names per call on the 31 real calls, and how many voices core finds at the microphone in a room that was recorded as a call. With one voice, the whole room shows as "Speaker 1". | Open. Not measured. |
| D109 | Not measured: which cause leaves the player with no length, audio that is still loading or a WAV header with size 0. The length now comes from the meeting file. | Open. If Play fails too, the WAV header is the cause. |
| D112 | A confirm of a wrong name in a rename saves a voice sample under that name when *Recognize this voice* is on. A second rename does not remove it. | Known cost. Settings can forget the voice. |
| D112 | A very small voice keeps its place in the colour order when its lines show as *Them*. A colour can be skipped, and two people six places apart share a colour. | Known cost. The name is always there. |
| D116 | On Windows, with a busy thread on every core, Whisper on the CPU is still many times slower. | Known limit. |
| D116 | On Windows with an NVIDIA card, the first transcript after an install or a driver update waits 13 to 17 s for the driver to compile shaders. | Known cost, once for each driver cache. A warm-up process after the model download is possible, but it is not a small change. D116 has the reasons. |
| D116 | Not measured: the voice detector on a Mac with every core busy. | Open. |

## Calendars

| Decision | Risk or open measurement | State today |
|---|---|---|
| D118 | Not tested: a real link of Google, Outlook or iCloud. Not known: whether each one gives the invited people, how soon a change shows, and whether it sends an ETag. | Open. Try one of each. |
| D118 | Not tested: the real Google sign-in, its warning page, a company account, and the ETag of the Calendar API. All tests use a stand-in. | Open. Needs the client id of the owner. |
| D118 | Not tested: the real Keychain. A signed update must read the entries of the version before it without a question. | Open. `cargo test the_store_of_this_system -- --ignored` writes and deletes one entry. On Windows it passed with the real Credential Manager on 2026-12-25: save, read, a link that is too long, remove and Reset. |
| D118 | The Windows part of `open_url` was not run. | Open. Test it on Windows. |
| D118 | Not tested: the notification with *Record call*, in the app on both systems. On Windows a button in a notification may not work. The banner in the window does not need it. | Open. |
| D118 | Not tested: `calendar-events --margin` with Calendars access, in a signed build. Without access it ends with code 2. | Open. |
| D118 | The names go to the pieces through a copy of core's rule. A new core can change the rule. | Known. A test compares the copy with core at each bump. A miss makes a meeting slow and not wrong. |
| D118 | *Remove* of a Google account does not end the access at Google. The key on this computer is deleted, and Google still lists Margin. | Known, by choice. The link beside *Remove* opens Google's page. |
| D118 | After a yes to "Is this…?" during a recording, the decoder does not get the names of the event, because core would refuse the pieces. | Known cost. The names are in the file. |
| D118 | A calendar that never gives a whole answer, such as a link with an event that Margin cannot read, stops the question and the folder for all calendars. | Known. A doubt gives *Not sorted*. |
| D118 | Google's policy forbids the use of its user data to train a model. A Claude account of a person can allow Anthropic to train on chats. Margin cannot see that setting. | Open. The owner decides before the check by Google. PRIVACY.md tells the user to switch it off. |
| D118 | An Outlook link does not name its owner, so Margin can offer a meeting that the user declined. | Known cost. |
| D118 | A link that Margin fetches over a company proxy does not work, because Margin goes straight to the provider. | Known. |
| D118 | `ureq` trusts its own list of certificate authorities. A company that opens TLS traffic breaks the calendars and shows "cannot reach this calendar". | Known. The model downloads have the same limit. |
| D152 | Not measured: the stall limit on a laptop that really sleeps, and the speed text on a second slow computer. The laptop of the report slept both times, its sleep events say so. | Open. |
| D153 | Not tried: *Write an email* with a mail program, because the test PC has none, and the GitHub form before `from-the-app.yml` is on `main`. The other buttons were tried in the running app on Windows. | Open. |

## The website

| Decision | Risk or open measurement | State today |
|---|---|---|
| D151 | The visits in Umami have no time limit. | Open. The owner can set one, and PRIVACY.md then changes. |
| D151 | The log of the analytics server holds IP addresses, also of browsers with *Do Not Track*. It is replaced by size and not after a fixed time. | Known cost. PRIVACY.md says it. |
