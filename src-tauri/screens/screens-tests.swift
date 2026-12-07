// Unit tests for screens-core.swift, with no test framework, so swiftc alone builds them:
//
//   xcrun swiftc -parse-as-library screens/screens-core.swift screens/screens-tests.swift -o <out>
//   <out>
//
// It prints one line per failed check and exits 1 when any check fails.

import Foundation

@main
struct ScreensTests {
    static var failures = 0

    static func check(_ condition: Bool, _ what: String, line: Int = #line) {
        if !condition {
            failures += 1
            print("FAIL line \(line): \(what)")
        }
    }

    static func window(_ id: UInt32, _ pid: Int32, _ owner: String, layer: Int = 0, alpha: Double = 1, width: Double = 1200, height: Double = 800) -> WindowInfo {
        WindowInfo(id: id, pid: pid, owner: owner, title: "", layer: layer, alpha: alpha, width: width, height: height)
    }

    static func main() {
        // Front to back: a menu-bar extra, Margin's window, a tiny palette, then the call.
        let windows = [
            window(1, 10, "Control Center", layer: 25),
            window(2, 99, "Margin", width: 900, height: 600),
            window(3, 30, "Keynote", width: 120, height: 90),
            window(4, 40, "zoom.us"),
            window(5, 50, "Safari"),
        ]
        check(pickWindow(windows, excludedPids: [99], apps: [])?.id == 4, "the frontmost normal window that is not Margin's")
        check(pickWindow(windows, excludedPids: [], apps: [])?.id == 2, "without the exclusion Margin's window would win")
        check(pickWindow(windows, excludedPids: [99, 40], apps: [])?.id == 5, "an excluded pid is skipped")
        check(pickWindow(windows, excludedPids: [99], apps: ["Safari"])?.id == 5, "an app filter skips other apps")
        check(pickWindow([window(6, 60, "Microsoft Teams")], excludedPids: [], apps: ["teams"])?.id == 6, "names match in part, case ignored")
        check(pickWindow(windows, excludedPids: [99], apps: ["Webex"]) == nil, "no meeting window")
        check(pickWindow([window(7, 70, "Notes", alpha: 0)], excludedPids: [], apps: []) == nil, "a transparent window")
        check(pickWindow([window(8, 80, "Dock")], excludedPids: [], apps: []) == nil, "a system owner")
        check(pickWindow(windows, excludedPids: [99], apps: [" ", ""])?.id == 4, "blank app names mean no filter")

        // The hash: a left-to-right ramp is all zeros, its mirror all ones.
        let ramp = (0..<72).map { UInt8(($0 % 9) * 20) }
        check(differenceHash(ramp) == 0, "a brightening ramp")
        check(differenceHash(ramp.reversed()) == UInt64.max, "a darkening ramp")
        var oneRow = ramp
        oneRow[0] = 255
        check(differenceHash(oneRow) == 1, "one brighter pixel sets bit 0")
        check(differenceHash([1, 2, 3]) == nil, "the wrong size")
        check(hex16(1) == "0000000000000001" && hex16(UInt64.max) == "ffffffffffffffff", "hex is 16 digits")

        // The arguments.
        let parsed = try? parseSnapArgs(["--out", "/t/a.png", "--exclude-pid", "12", "--exclude-pid", "13", "--apps", "zoom.us,Teams", "--no-ocr"])
        check(parsed == SnapArgs(out: "/t/a.png", excludedPids: [12, 13], apps: ["zoom.us", "Teams"], hashOnly: false, ocr: false), "all flags")
        check((try? parseSnapArgs(["--hash-only"]))?.hashOnly == true, "hash only needs no --out")
        check((try? parseSnapArgs([])) == nil, "--out is needed")
        check((try? parseSnapArgs(["--exclude-pid", "x", "--hash-only"])) == nil, "a pid must be a number")
        check((try? parseSnapArgs(["--out"])) == nil, "a flag without its value")
        check((try? parseSnapArgs(["--hash-only", "--what"])) == nil, "an unknown flag")

        // The answer is one JSON line with sorted keys and no nulls.
        let ok = SnapAnswer(ok: true, app: "zoom.us", title: "Sync", pid: 4, width: 2, height: 1, hash: "00ff", image: "/t/a b.png", text: "line one\n\"two\"")
        check(encodeAnswer(ok) == #"{"app":"zoom.us","hash":"00ff","height":1,"image":"/t/a b.png","ok":true,"pid":4,"text":"line one\n\"two\"","title":"Sync","width":2}"#, "the success line: \(encodeAnswer(ok))")
        check(encodeAnswer(.failure("no-window", "None.")) == #"{"error":"no-window","message":"None.","ok":false}"#, "the failure line")

        // Reading order: rows from the top, then left to right.
        let order = readingOrder([("b", 0.5, 0.80), ("c", 0.1, 0.50), ("a", 0.1, 0.805)])
        check(order == ["a", "b", "c"], "reading order: \(order)")

        if failures > 0 {
            print("\(failures) checks failed")
            exit(1)
        }
        print("all screens-core checks passed")
    }
}
