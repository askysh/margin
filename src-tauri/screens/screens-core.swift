// The parts of margin-screens that need no screen, no permission and no framework beyond
// Foundation: the window choice, the image hash, the arguments and the JSON answer. The
// unit tests (screens-tests.swift) compile this file with their own main.

import Foundation

/// One on-screen window, as CGWindowListCopyWindowInfo describes it, front to back.
struct WindowInfo: Equatable {
    var id: UInt32
    var pid: Int32
    var owner: String
    var title: String
    var layer: Int
    var alpha: Double
    var width: Double
    var height: Double
}

/// Owners that draw over every app and are never the window someone shares.
let systemOwners: Set<String> = ["Window Server", "Dock", "Control Center", "Notification Center", "SystemUIServer", "Spotlight", "screencaptureui"]

/// A window smaller than this is a palette, a badge or a menu, not a shared screen.
let minWindowWidth = 200.0
let minWindowHeight = 150.0

/// Is this the window of a call, for sure? The answer is no when the name of the app and the
/// title of the window do not prove it, and then nothing is captured:
///
/// - Zoom: the meeting window has a title of its own. The other windows of Zoom (chat, the start
///   window) have others.
/// - Google Meet as an app of its own ("Install Google Meet" in Chrome). In a call its title is
///   "Meet - <the meeting>".
/// - A browser window never counts. The system does not say if it is a private one, and its tab
///   can change at any time.
/// - Teams and Webex never count: a chat can have the same title as a meeting.
func isMeetingWindow(owner: String, title: String) -> Bool {
    switch owner {
    case "zoom.us":
        return ["Zoom Meeting", "Zoom Webinar"].contains { title == $0 || title.hasPrefix($0 + " ") }
    case "Google Meet":
        let app = "Google Meet - "
        let page = title.hasPrefix(app) ? String(title.dropFirst(app.count)) : title
        return page.hasPrefix("Meet - ") || page.hasPrefix("Meet \u{2013} ")
    default:
        return false
    }
}

/// The frontmost window that is a normal app window, not one of `excludedPids` (Margin's own
/// windows and this helper), and, with `meeting`, the window of a call.
func pickWindow(_ windows: [WindowInfo], excludedPids: Set<Int32>, meeting: Bool) -> WindowInfo? {
    windows.first { w in
        guard w.layer == 0, w.alpha > 0, w.width >= minWindowWidth, w.height >= minWindowHeight else { return false }
        guard !excludedPids.contains(w.pid), !systemOwners.contains(w.owner) else { return false }
        return !meeting || isMeetingWindow(owner: w.owner, title: w.title)
    }
}

/// A difference hash of a 9 x 8 grayscale thumbnail, row by row: bit i is set when a pixel
/// is brighter than its right neighbour. Two images of the same slide differ in a few bits,
/// a new slide in many. Returns nil for a thumbnail of the wrong size.
func differenceHash(_ gray: [UInt8]) -> UInt64? {
    guard gray.count == 72 else { return nil }
    var hash: UInt64 = 0
    var bit: UInt64 = 0
    for row in 0..<8 {
        for col in 0..<8 {
            if gray[row * 9 + col] > gray[row * 9 + col + 1] {
                hash |= (1 << bit)
            }
            bit += 1
        }
    }
    return hash
}

func hex16(_ value: UInt64) -> String {
    let digits = String(value, radix: 16)
    return String(repeating: "0", count: max(0, 16 - digits.count)) + digits
}

struct SnapArgs: Equatable {
    var out: String?
    var excludedPids: Set<Int32> = []
    var meeting = false
    var hashOnly = false
    var ocr = true
}

enum ArgError: Error, Equatable {
    case usage(String)
}

/// `snap --out <png> [--exclude-pid <pid>]... [--meeting] [--hash-only] [--no-ocr]`
func parseSnapArgs(_ args: [String]) throws -> SnapArgs {
    var parsed = SnapArgs()
    var i = 0
    func value(_ flag: String) throws -> String {
        i += 1
        guard i < args.count else { throw ArgError.usage("\(flag) needs a value") }
        return args[i]
    }
    while i < args.count {
        switch args[i] {
        case "--out": parsed.out = try value("--out")
        case "--exclude-pid":
            let raw = try value("--exclude-pid")
            guard let pid = Int32(raw) else { throw ArgError.usage("--exclude-pid needs a number, not \(raw)") }
            parsed.excludedPids.insert(pid)
        case "--meeting": parsed.meeting = true
        case "--hash-only": parsed.hashOnly = true
        case "--no-ocr": parsed.ocr = false
        default: throw ArgError.usage("unknown argument \(args[i])")
        }
        i += 1
    }
    if !parsed.hashOnly && parsed.out == nil {
        throw ArgError.usage("--out is needed unless --hash-only")
    }
    return parsed
}

/// The one line the helper prints. `error` is one of: usage, no-access, no-window,
/// capture-failed, write-failed.
struct SnapAnswer: Encodable, Equatable {
    var ok: Bool
    var error: String?
    var message: String?
    var app: String?
    var title: String?
    var pid: Int32?
    var width: Int?
    var height: Int?
    var hash: String?
    var image: String?
    var text: String?

    static func failure(_ error: String, _ message: String) -> SnapAnswer {
        SnapAnswer(ok: false, error: error, message: message)
    }
}

func encodeAnswer(_ answer: SnapAnswer) -> String {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
    guard let data = try? encoder.encode(answer), let line = String(data: data, encoding: .utf8) else {
        return #"{"error":"capture-failed","message":"could not encode the answer","ok":false}"#
    }
    return line
}

/// Recognized lines in reading order: top to bottom, then left to right. Vision's boxes have
/// their origin at the bottom left, so a larger y is higher on the screen. Lines whose
/// middles are within `rowTolerance` of each other count as one row.
func readingOrder(_ lines: [(text: String, x: Double, y: Double)], rowTolerance: Double = 0.01) -> [String] {
    lines.sorted { a, b in
        if abs(a.y - b.y) > rowTolerance { return a.y > b.y }
        return a.x < b.x
    }.map { $0.text }
}
