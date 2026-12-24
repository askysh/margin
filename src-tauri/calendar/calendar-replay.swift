// The first part of the `calendar-events` helper. `build.rs` puts it before the helper of the
// pinned minutes-core and compiles both as one script (DECISIONS.md D105).
//
// Core makes decode hints from a calendar event only when it looks up the event itself, with
// this helper. Margin has the event already, and wants the hints of that one event. So it
// writes the event to a file and lets core look it up under a time that no recording has
// (`calendar_lookup.rs`). Core sends that time as the third argument. When the file for it
// exists, the helper prints it and ends here, before it opens the calendar.

import Foundation

func replayGivenEvent() {
    let arguments = CommandLine.arguments
    guard arguments.count == 4, let time = Int64(arguments[3]),
          let home = ProcessInfo.processInfo.environment["MINUTES_HOME"], !home.isEmpty,
          let event = FileManager.default.contents(atPath: "\(home)/calendar-replay/\(time).jsonl")
    else { return }
    FileHandle.standardOutput.write(event)
    exit(0)
}

replayGivenEvent()

