// margin-screens: one snapshot of a shared screen for Margin (DECISIONS.md D207).
//
// `margin-screens snap --out <png> [--exclude-pid <pid>]... [--meeting] [--hash-only] [--no-ocr]`
//
// It picks the frontmost normal window that is not Margin's, and with `--meeting` only the
// window of a call (screens-core.swift), captures
// it with ScreenCaptureKit, writes a PNG, reads its text with Vision (accurate, with language
// correction) and prints one JSON line (`SnapAnswer`). `--hash-only` captures and prints
// only the image hash, for the auto-capture check, and writes nothing. It never asks for
// Screen Recording access: Margin asks in its own process, so the prompt names Margin.
// The exit code is 0 when it printed an answer, 2 for bad arguments.

import CoreGraphics
import Foundation
import ImageIO
import ScreenCaptureKit
import UniformTypeIdentifiers
import Vision

@main
struct MarginScreens {
    static func main() async {
        let args = Array(CommandLine.arguments.dropFirst())
        guard args.first == "snap" else {
            print(encodeAnswer(.failure("usage", "usage: margin-screens snap --out <png> [--exclude-pid <pid>] [--meeting] [--hash-only] [--no-ocr]")))
            exit(2)
        }
        let parsed: SnapArgs
        do {
            parsed = try parseSnapArgs(Array(args.dropFirst()))
        } catch ArgError.usage(let message) {
            print(encodeAnswer(.failure("usage", message)))
            exit(2)
        } catch {
            print(encodeAnswer(.failure("usage", "\(error)")))
            exit(2)
        }
        var excluded = parsed.excludedPids
        excluded.insert(ProcessInfo.processInfo.processIdentifier)
        print(encodeAnswer(await snap(parsed, excluded: excluded)))
    }
}

func snap(_ args: SnapArgs, excluded: Set<Int32>) async -> SnapAnswer {
    guard CGPreflightScreenCaptureAccess() else {
        return .failure("no-access", "Margin has no Screen Recording access.")
    }
    guard let window = pickWindow(onScreenWindows(), excludedPids: excluded, meeting: args.meeting) else {
        return .failure("no-window", args.meeting ? "No meeting window is on screen." : "No window to capture.")
    }
    let image: CGImage
    do {
        image = try await capture(windowID: window.id)
    } catch {
        return .failure("capture-failed", error.localizedDescription)
    }
    // The window can show something else since it was picked.
    if args.meeting && !onScreenWindows().contains(where: { $0.id == window.id && isMeetingWindow(owner: $0.owner, title: $0.title) }) {
        return .failure("no-window", "The meeting window changed during the capture.")
    }
    var answer = SnapAnswer(ok: true, app: window.owner, title: window.title, pid: window.pid, width: image.width, height: image.height)
    answer.hash = thumbnailHash(image).map(hex16)
    if args.hashOnly {
        return answer
    }
    guard let out = args.out, writePNG(image, to: URL(fileURLWithPath: out)) else {
        return .failure("write-failed", "Could not write the image.")
    }
    answer.image = out
    if args.ocr {
        answer.text = recognizeText(image)
    }
    return answer
}

func onScreenWindows() -> [WindowInfo] {
    let options: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    guard let list = CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [[String: Any]] else { return [] }
    return list.compactMap { entry in
        guard let id = entry[kCGWindowNumber as String] as? UInt32,
              let pid = entry[kCGWindowOwnerPID as String] as? Int32 else { return nil }
        let bounds = entry[kCGWindowBounds as String] as? [String: Any] ?? [:]
        return WindowInfo(
            id: id,
            pid: pid,
            owner: entry[kCGWindowOwnerName as String] as? String ?? "",
            title: entry[kCGWindowName as String] as? String ?? "",
            layer: entry[kCGWindowLayer as String] as? Int ?? 0,
            alpha: entry[kCGWindowAlpha as String] as? Double ?? 1,
            width: bounds["Width"] as? Double ?? 0,
            height: bounds["Height"] as? Double ?? 0
        )
    }
}

struct CaptureError: LocalizedError {
    var errorDescription: String?
}

func capture(windowID: UInt32) async throws -> CGImage {
    let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
    guard let window = content.windows.first(where: { $0.windowID == windowID }) else {
        throw CaptureError(errorDescription: "The window closed before the capture.")
    }
    let filter = SCContentFilter(desktopIndependentWindow: window)
    let config = SCStreamConfiguration()
    let scale = Double(filter.pointPixelScale)
    config.width = max(1, Int(window.frame.width * scale))
    config.height = max(1, Int(window.frame.height * scale))
    config.showsCursor = false
    return try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
}

/// The 9 x 8 grayscale thumbnail for `differenceHash`.
func thumbnailHash(_ image: CGImage) -> UInt64? {
    var pixels = [UInt8](repeating: 0, count: 72)
    let drawn = pixels.withUnsafeMutableBytes { buffer -> Bool in
        guard let context = CGContext(
            data: buffer.baseAddress, width: 9, height: 8, bitsPerComponent: 8, bytesPerRow: 9,
            space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue
        ) else { return false }
        context.interpolationQuality = .medium
        context.draw(image, in: CGRect(x: 0, y: 0, width: 9, height: 8))
        return true
    }
    return drawn ? differenceHash(pixels) : nil
}

func writePNG(_ image: CGImage, to url: URL) -> Bool {
    guard let destination = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else { return false }
    CGImageDestinationAddImage(destination, image, nil)
    return CGImageDestinationFinalize(destination)
}

func recognizeText(_ image: CGImage) -> String {
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = true
    let handler = VNImageRequestHandler(cgImage: image, options: [:])
    do {
        try handler.perform([request])
    } catch {
        return ""
    }
    let lines = (request.results ?? []).compactMap { observation -> (text: String, x: Double, y: Double)? in
        guard let best = observation.topCandidates(1).first else { return nil }
        let box = observation.boundingBox
        return (best.string, Double(box.minX), Double(box.midY))
    }
    return readingOrder(lines).joined(separator: "\n")
}
