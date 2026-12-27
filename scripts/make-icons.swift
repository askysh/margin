// The one source for Margin's brand images. It draws every icon and logo file from the
// same geometry, so they always match.
//
//   swift scripts/make-icons.swift            (from the repo root; or: bun run icons)
//
// It writes:
//   src-tauri/icons/  app-icon.png (1024), icon.png (512), 32x32.png, 128x128.png,
//                     128x128@2x.png, icon.icns (all 10 sizes, through iconutil),
//                     tray-template.png (menu bar, 44 px = 22 pt @2x, with a drawing of 18 pt)
//   docs/images/      app-icon-light.png, app-icon-dark.png (256), social-preview.png (1280x640)
//   src/components/logoMark.ts   the mark as SVG path data, for <Logo />
//   src-tauri/icons/icon.ico     the Windows program icon (16 to 256 px)
//   windows/msix/Assets/         the MSIX package logos (docs/windows-store.md)
//   windows/store/               the Microsoft Store listing images
//
// The mark ("Fading M", DECISIONS.md D103): the green line is the margin. The stroke is a
// sound that becomes an M.
import AppKit
import CoreText

let root = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "."
let iconsDir = "\(root)/src-tauri/icons"
let docsDir = "\(root)/docs/images"
let srgb = CGColorSpace(name: CGColorSpace.sRGB)!

func rgb(_ hex: UInt32, _ a: CGFloat = 1) -> CGColor {
    CGColor(srgbRed: CGFloat((hex >> 16) & 0xff) / 255, green: CGFloat((hex >> 8) & 0xff) / 255,
            blue: CGFloat(hex & 0xff) / 255, alpha: a)
}

// MARK: - Palette

struct Palette {
    let paperTop, paperBottom, rule, ink: CGColor
    let rim: CGFloat
}
let light = Palette(paperTop: rgb(0xfbfcf8), paperBottom: rgb(0xe4eadf),
                    rule: rgb(0x3f7d66), ink: rgb(0x1c2430), rim: 0.9)
let dark = Palette(paperTop: rgb(0x2b353d), paperBottom: rgb(0x151a1f),
                   rule: rgb(0x7fbfa6), ink: rgb(0xe8ede6), rim: 0.32)

// MARK: - Geometry (1024 design units, top-left origin)

/// The macOS 26 icon grid: an 824 body centred on the 1024 canvas.
let body = CGRect(x: 100, y: 100, width: 824, height: 824)
let bodyRadius: CGFloat = 185.4

/// Apple's continuous-corner rounded rect.
func squircle(_ r: CGRect, _ radius: CGFloat) -> CGPath {
    let p = CGMutablePath()
    let k = min(radius, min(r.width, r.height) / 2 / 1.52866483)
    func tl(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: r.minX + x * k, y: r.minY + y * k) }
    func tr(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: r.maxX - x * k, y: r.minY + y * k) }
    func br(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: r.maxX - x * k, y: r.maxY - y * k) }
    func bl(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: r.minX + x * k, y: r.maxY - y * k) }
    func inward(_ f: (CGFloat, CGFloat) -> CGPoint) {
        p.addCurve(to: f(0.66993427, 0.06549600), control1: f(1.08849323, 0), control2: f(0.86840689, 0))
        p.addLine(to: f(0.63149399, 0.07491100))
        p.addCurve(to: f(0.07491176, 0.63149399), control1: f(0.37282392, 0.16905899), control2: f(0.16906013, 0.37282401))
        p.addCurve(to: f(0, 1.52866483), control1: f(0, 0.86840701), control2: f(0, 1.08849299))
    }
    func outward(_ f: (CGFloat, CGFloat) -> CGPoint) {
        p.addCurve(to: f(0.07491176, 0.63149399), control1: f(0, 1.08849299), control2: f(0, 0.86840701))
        p.addCurve(to: f(0.63149399, 0.07491100), control1: f(0.16906013, 0.37282401), control2: f(0.37282392, 0.16905899))
        p.addLine(to: f(0.66993427, 0.06549600))
        p.addCurve(to: f(1.52866483, 0), control1: f(0.86840689, 0), control2: f(1.08849323, 0))
    }
    p.move(to: tl(1.52866483, 0))
    p.addLine(to: tr(1.52866483, 0)); inward(tr)
    p.addLine(to: br(0, 1.52866483)); outward(br)
    p.addLine(to: bl(1.52866483, 0)); inward(bl)
    p.addLine(to: tl(0, 1.52866483)); outward(tl)
    p.closeSubpath()
    return p
}

/// The mark: the margin line, and one stroke that starts as a sound and becomes an M.
struct Mark {
    /// The margin line, as a capsule.
    let rule: CGRect
    /// The M: a start point, then cubic curves (two controls and an end).
    let start: CGPoint
    let curves: [[CGPoint]]
    let stroke: CGFloat

    /// The master, on a 100 x 100 box: a line and an M, both 11 wide.
    static let master = Mark(rule: CGRect(x: 5.5, y: 4.5, width: 11, height: 91), start: CGPoint(x: 29, y: 82),
                             curves: points([[33, 40, 36, 12, 43, 12], [50, 12, 51, 64, 59, 64],
                                             [67, 64, 66, 34, 73, 34], [80, 34, 80, 74, 92, 64]]), stroke: 11)

    /// The small mark, drawn for the 18 pt menu bar, 1 unit a point. The margin line sits on
    /// whole points, so it is sharp at 1x and at 2x. The second arch is higher than in the
    /// master and the last leg ends in a foot, so the M keeps its three legs.
    static let small = Mark(rule: CGRect(x: 1, y: 2, width: 2, height: 14), start: CGPoint(x: 5.6, y: 15),
                            curves: points([[6.0, 9, 6.5, 3, 7.9, 3], [9.5, 3, 9.2, 11.4, 10.8, 11.4],
                                            [12.2, 11.4, 12.1, 6.4, 13.4, 6.4], [14.8, 6.4, 14.2, 13.6, 16.2, 12.6]]), stroke: 1.9)

    /// The 16 px icon, drawn on its pixels: thinner strokes and wide arches, so there is still
    /// paper between the legs of the M.
    static let micro = Mark(rule: CGRect(x: 2, y: 3, width: 1, height: 10), start: CGPoint(x: 4.6, y: 12.4),
                            curves: points([[4.9, 8, 5.4, 3.7, 6.4, 3.7], [7.7, 3.7, 7.4, 10.3, 8.7, 10.3],
                                            [9.8, 10.3, 9.6, 6.5, 10.8, 6.5], [11.9, 6.5, 11.6, 11.3, 13.4, 10.9]]), stroke: 1.2)

    static func points(_ rows: [[CGFloat]]) -> [[CGPoint]] {
        rows.map { r in stride(from: 0, to: r.count, by: 2).map { CGPoint(x: r[$0], y: r[$0 + 1]) } }
    }

    var path: CGPath {
        let p = CGMutablePath()
        p.move(to: start)
        for c in curves { p.addCurve(to: c[2], control1: c[0], control2: c[1]) }
        return p
    }

    /// What the mark covers, stroke widths included.
    var bounds: CGRect {
        path.copy(strokingWithWidth: stroke, lineCap: .round, lineJoin: .round, miterLimit: 10).boundingBoxOfPath.union(rule)
    }

    /// The mark scaled by `k` with the middle of its bounds at `c`.
    func placed(_ k: CGFloat, at c: CGPoint) -> Mark {
        let b = bounds
        func f(_ p: CGPoint) -> CGPoint { CGPoint(x: c.x + (p.x - b.midX) * k, y: c.y + (p.y - b.midY) * k) }
        let o = f(rule.origin)
        return Mark(rule: CGRect(x: o.x, y: o.y, width: rule.width * k, height: rule.height * k), start: f(start),
                    curves: curves.map { $0.map(f) }, stroke: stroke * k)
    }

    /// The mark with its margin line on whole pixels of the canvas that `ctm` draws on. The M
    /// moves with the line, so the gap between them does not change.
    func snapped(_ ctm: CGAffineTransform) -> Mark {
        let px = 1 / abs(ctm.a)
        func r(_ v: CGFloat, _ origin: CGFloat) -> CGFloat { ((v / px + origin).rounded() - origin) * px }
        let w = max(1, (rule.width / px).rounded()) * px, x = r(rule.minX, ctm.tx), y = r(rule.minY, -ctm.ty)
        let dx = (x + w) - rule.maxX
        func f(_ p: CGPoint) -> CGPoint { CGPoint(x: p.x + dx, y: p.y) }
        return Mark(rule: CGRect(x: x, y: y, width: w, height: r(rule.maxY, -ctm.ty) - y), start: f(start),
                    curves: curves.map { $0.map(f) }, stroke: stroke)
    }

    /// SVG path data for the M.
    var svg: String {
        func f(_ p: CGPoint) -> String { "\(num(p.x)) \(num(p.y))" }
        return "M\(f(start))" + curves.map { "C" + $0.map(f).joined(separator: " ") }.joined()
    }
}

/// A number for SVG and TypeScript: no more decimals than it needs.
func num(_ v: CGFloat) -> String { String(format: "%g", (v * 100).rounded() / 100) }

/// The mark for an icon, in 1024 units. Large icons show the master at 56 % of the body.
/// Small icons show the small mark, larger on the body and snapped to the pixels.
func iconMark(_ ctm: CGAffineTransform) -> Mark {
    let size = body.width * abs(ctm.a)    // of the body, in pixels
    let centre = CGPoint(x: body.midX, y: body.midY)
    if size >= 76 { return Mark.master.placed(body.width * 0.56 / 100, at: centre) }
    if size >= 48 { return Mark.master.placed(body.width * 0.62 / 100, at: centre).snapped(ctm) }
    if size < 15 { return Mark.micro.placed(body.width * 0.86 / Mark.micro.bounds.width, at: centre).snapped(ctm) }
    let share: CGFloat = size < 26 ? 0.72 : 0.66
    return Mark.small.placed(body.width * share / Mark.small.bounds.width, at: centre).snapped(ctm)
}

// MARK: - Drawing

func fillCapsule(_ c: CGContext, _ r: CGRect, _ color: CGColor) {
    let rad = min(r.width, r.height) / 2
    c.addPath(CGPath(roundedRect: r, cornerWidth: rad, cornerHeight: rad, transform: nil))
    c.setFillColor(color); c.fillPath()
}

func drawMark(_ c: CGContext, _ m: Mark, rule: CGColor, ink: CGColor) {
    fillCapsule(c, m.rule, rule)
    c.addPath(m.path); c.setStrokeColor(ink); c.setLineWidth(m.stroke)
    c.setLineCap(.round); c.setLineJoin(.round); c.strokePath()
}

/// The app icon: shadow, paper body, the mark, a glassy rim.
func drawIcon(_ c: CGContext, _ pal: Palette) {
    let shape = squircle(body, bodyRadius)
    // Shadows ignore the transform: their offset and blur are in device pixels, y up.
    let px = abs(c.ctm.a)
    let m = iconMark(c.ctm)
    c.saveGState()
    c.setShadow(offset: CGSize(width: 0, height: -12 * px), blur: 28 * px, color: rgb(0x000000, 0.3))
    c.addPath(shape); c.setFillColor(pal.paperBottom); c.fillPath()
    c.restoreGState()

    c.saveGState()
    c.addPath(shape); c.clip()
    let paper = CGGradient(colorsSpace: srgb, colors: [pal.paperTop, pal.paperBottom] as CFArray, locations: [0, 1])!
    c.drawLinearGradient(paper, start: CGPoint(x: 0, y: 100), end: CGPoint(x: 0, y: 924), options: [])
    drawMark(c, m, rule: pal.rule, ink: pal.ink)
    c.restoreGState()

    // Rim: bright along the top edge, gone by the middle, a little dark at the bottom.
    c.saveGState()
    c.addPath(shape); c.clip()
    c.addPath(squircle(body.insetBy(dx: 1.5, dy: 1.5), bodyRadius - 1.5)); c.setLineWidth(3)
    c.replacePathWithStrokedPath(); c.clip()
    let rim = CGGradient(colorsSpace: srgb, colors: [rgb(0xffffff, pal.rim), rgb(0xffffff, 0), rgb(0x000000, 0.12)] as CFArray,
                         locations: [0, 0.5, 1])!
    c.drawLinearGradient(rim, start: CGPoint(x: 0, y: 100), end: CGPoint(x: 0, y: 924), options: [])
    c.restoreGState()
}

/// Menu bar template: black on transparent, which macOS tints. It is the same
/// while Margin records: the red dot is in the title next to it (tray.rs), because a template
/// image has no colour of its own.
/// The drawing has 18 units a side, in the middle of 22. The tray crate draws the image as high
/// as the menu bar, 22 points, so the free space around the drawing is part of the image.
func drawTray(_ c: CGContext) {
    c.translateBy(x: 2, y: 2)
    drawMark(c, .small, rule: rgb(0x000000), ink: rgb(0x000000))
}

/// Draws in 1024 units onto a canvas of `w`x`h` px, top-left origin.
func render(_ w: Int, _ h: Int, _ path: String, unit: CGFloat = 1024, _ draw: (CGContext) -> Void) {
    let c = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0, space: srgb,
                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    c.translateBy(x: 0, y: CGFloat(h))
    c.scaleBy(x: CGFloat(min(w, h)) / unit, y: -CGFloat(min(w, h)) / unit)
    draw(c)
    let png = NSBitmapImageRep(cgImage: c.makeImage()!).representation(using: .png, properties: [:])!
    try! png.write(to: URL(fileURLWithPath: path))
}

func icon(_ px: Int, _ path: String, _ pal: Palette = light) {
    render(px, px, path) { drawIcon($0, pal) }
}

// MARK: - Windows and the Microsoft Store

/// Windows draws no plate behind an icon and gives it less room than macOS does. So the body
/// fills 90% of the canvas here, not the 80% of the macOS grid.
func winIcon(_ px: Int, _ path: String) {
    render(px, px, path) { c in
        let k: CGFloat = 0.90 * 1024 / body.width
        c.translateBy(x: 512, y: 512); c.scaleBy(x: k, y: k); c.translateBy(x: -512, y: -512)
        drawIcon(c, light)
    }
}

/// An .ico file is a small directory followed by one PNG for each size. A size of 256 is
/// written as 0, because the field is one byte.
func ico(_ sizes: [Int], _ path: String) {
    let pngs = sizes.map { px -> Data in
        let tmp = NSTemporaryDirectory() + "margin-ico-\(getpid())-\(px).png"
        winIcon(px, tmp)
        defer { try? FileManager.default.removeItem(atPath: tmp) }
        return try! Data(contentsOf: URL(fileURLWithPath: tmp))
    }
    var out = Data()
    func le16(_ v: Int) { out.append(UInt8(v & 0xff)); out.append(UInt8((v >> 8) & 0xff)) }
    func le32(_ v: Int) { le16(v & 0xffff); le16((v >> 16) & 0xffff) }
    le16(0); le16(1); le16(sizes.count)
    var offset = 6 + 16 * sizes.count
    for (px, png) in zip(sizes, pngs) {
        out.append(UInt8(px % 256)); out.append(UInt8(px % 256)); out.append(0); out.append(0)
        le16(1); le16(32); le32(png.count); le32(offset)
        offset += png.count
    }
    pngs.forEach { out.append($0) }
    try! out.write(to: URL(fileURLWithPath: path))
}

/// Store art: the macOS-shaped icon in the middle of a sheet of the app's paper.
/// `w` and `h` are in pixels. The icon takes `share` of the shorter side.
func storeArt(_ w: Int, _ h: Int, _ path: String, share: CGFloat) {
    render(w, h, path) { c in
        let W: CGFloat = 1024 * CGFloat(w) / CGFloat(min(w, h)), H: CGFloat = 1024 * CGFloat(h) / CGFloat(min(w, h))
        let paper = CGGradient(colorsSpace: srgb, colors: [light.paperTop, light.paperBottom] as CFArray, locations: [0, 1])!
        c.drawLinearGradient(paper, start: .zero, end: CGPoint(x: 0, y: H), options: [])
        let k = share * 1024 / body.width
        c.translateBy(x: W / 2, y: H / 2); c.scaleBy(x: k, y: k); c.translateBy(x: -512, y: -512)
        drawIcon(c, light)
    }
}

// MARK: - Social preview

func recursive(size: CGFloat, weight: CGFloat, casual: CGFloat) -> CTFont {
    let url = URL(fileURLWithPath: "\(root)/node_modules/@fontsource-variable/recursive/files/recursive-latin-full-normal.woff2")
    guard let descs = CTFontManagerCreateFontDescriptorsFromURL(url as CFURL) as? [CTFontDescriptor], let d = descs.first else {
        fatalError("Recursive not found at \(url.path). Run bun install first.")
    }
    func tag(_ s: String) -> Int { s.unicodeScalars.reduce(0) { $0 << 8 | Int($1.value) } }
    let axes = [tag("wght"): weight, tag("CASL"): casual, tag("MONO"): 0, tag("slnt"): 0, tag("CRSV"): 0.5] as [Int: CGFloat]
    let v = CTFontDescriptorCreateCopyWithAttributes(d, [kCTFontVariationAttribute: axes] as CFDictionary)
    return CTFontCreateWithFontDescriptor(v, size, nil)
}

func text(_ c: CGContext, _ s: String, _ font: CTFont, _ color: CGColor, x: CGFloat, baseline: CGFloat, tracking: CGFloat = 0) {
    let attrs: [NSAttributedString.Key: Any] = [.init(kCTFontAttributeName as String): font,
                                                .init(kCTForegroundColorAttributeName as String): color,
                                                .init(kCTKernAttributeName as String): tracking]
    let line = CTLineCreateWithAttributedString(NSAttributedString(string: s, attributes: attrs))
    c.saveGState()
    c.textMatrix = .identity
    c.translateBy(x: x, y: baseline); c.scaleBy(x: 1, y: -1)
    c.textPosition = .zero
    CTLineDraw(line, c)
    c.restoreGState()
}

/// 1280x640: a ruled page, the icon in the margin, the name and the tagline on the lines.
func drawSocial(_ c: CGContext) {
    let W: CGFloat = 1280, H: CGFloat = 640
    let paper = CGGradient(colorsSpace: srgb, colors: [rgb(0xf3f6ef), rgb(0xe6ece1)] as CFArray, locations: [0, 1])!
    c.drawLinearGradient(paper, start: .zero, end: CGPoint(x: 0, y: H), options: [])
    // Ruling on the page side only, so the margin is a clean column for the icon.
    let marginX: CGFloat = 476
    c.setFillColor(rgb(0xd3dcd0))
    var y: CGFloat = 12
    while y < H { c.fill(CGRect(x: marginX, y: y, width: W - marginX, height: 2)); y += 56 }
    c.setFillColor(rgb(0x5e9480, 0.55)); c.fill(CGRect(x: marginX, y: 0, width: 3, height: H))
    // Icon, 360 px, centred in the margin.
    c.saveGState()
    c.translateBy(x: 238 - 180, y: H / 2 - 180); c.scaleBy(x: 360 / 1024, y: 360 / 1024)
    drawIcon(c, light)
    c.restoreGState()
    // Name and tagline sit on the ruling (lines at 12 + 56n).
    let tagline = NSFont.systemFont(ofSize: 38, weight: .regular) as CTFont
    text(c, "Margin", recursive(size: 150, weight: 680, casual: 1), rgb(0x1c2430), x: 534, baseline: 292, tracking: -3)
    text(c, "Notes in your words.", tagline, rgb(0x445060), x: 540, baseline: 404)
    text(c, "Transcripts on the side.", tagline, rgb(0x445060), x: 540, baseline: 460)
}

// MARK: - Output

try! FileManager.default.createDirectory(atPath: docsDir, withIntermediateDirectories: true)

icon(1024, "\(iconsDir)/app-icon.png")
icon(512, "\(iconsDir)/icon.png")
icon(32, "\(iconsDir)/32x32.png")
icon(128, "\(iconsDir)/128x128.png")
icon(256, "\(iconsDir)/128x128@2x.png")

let iconset = NSTemporaryDirectory() + "margin-\(getpid()).iconset"
try! FileManager.default.createDirectory(atPath: iconset, withIntermediateDirectories: true)
for pt in [16, 32, 128, 256, 512] {
    icon(pt, "\(iconset)/icon_\(pt)x\(pt).png")
    icon(pt * 2, "\(iconset)/icon_\(pt)x\(pt)@2x.png")
}
let iconutil = Process()
iconutil.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
iconutil.arguments = ["-c", "icns", iconset, "-o", "\(iconsDir)/icon.icns"]
try! iconutil.run(); iconutil.waitUntilExit()
precondition(iconutil.terminationStatus == 0, "iconutil failed")
try? FileManager.default.removeItem(atPath: iconset)

render(44, 44, "\(iconsDir)/tray-template.png", unit: 22, drawTray)

icon(256, "\(docsDir)/app-icon-light.png", light)
icon(256, "\(docsDir)/app-icon-dark.png", dark)
render(1280, 640, "\(docsDir)/social-preview.png", unit: 640, drawSocial)

// Windows: the program icon, the MSIX package logos and the Store listing images. The file
// names in Assets are the ones Windows looks for (docs/windows-store.md).
let assetsDir = "\(root)/windows/msix/Assets", storeDir = "\(root)/windows/store"
for dir in [assetsDir, storeDir] { try! FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true) }
ico([16, 24, 32, 48, 64, 256], "\(iconsDir)/icon.ico")
winIcon(44, "\(assetsDir)/Square44x44Logo.png")
winIcon(88, "\(assetsDir)/Square44x44Logo.scale-200.png")
for px in [16, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96, 256] {
    winIcon(px, "\(assetsDir)/Square44x44Logo.targetsize-\(px).png")
    winIcon(px, "\(assetsDir)/Square44x44Logo.targetsize-\(px)_altform-unplated.png")
}
winIcon(150, "\(assetsDir)/Square150x150Logo.png")
winIcon(300, "\(assetsDir)/Square150x150Logo.scale-200.png")
winIcon(50, "\(assetsDir)/StoreLogo.png")
winIcon(100, "\(assetsDir)/StoreLogo.scale-200.png")
winIcon(300, "\(storeDir)/app-tile-300.png")
storeArt(2160, 2160, "\(storeDir)/box-art-2160.png", share: 0.56)
storeArt(1440, 2160, "\(storeDir)/poster-1440x2160.png", share: 0.62)

// The bare mark for the UI: the icon without its tile, drawn straight on the app's paper.
func markSource(_ m: Mark, box: CGRect) -> String {
    """
      {
        viewBox: "\(num(box.minX)) \(num(box.minY)) \(num(box.width)) \(num(box.height))",
        rule: { x: \(num(m.rule.minX)), y: \(num(m.rule.minY)), width: \(num(m.rule.width)), height: \(num(m.rule.height)) },
        stroke: \(num(m.stroke)),
        line: "\(m.svg)",
      }
    """
}
let ts = """
// Generated by scripts/make-icons.swift. Do not edit: change the script and run `bun run icons`.
// The Margin mark: the margin line, and the stroke that starts as a sound and becomes an M.

export type MarkGeometry = {
  viewBox: string;
  rule: { x: number; y: number; width: number; height: number };
  stroke: number;
  line: string;
};

/** For 40 px and up. */
export const MARK: MarkGeometry =
\(markSource(.master, box: CGRect(x: 0, y: 0, width: 100, height: 100)));

/** Under 40 px: the menu bar drawing. At 16 px its margin line is on whole pixels. */
export const MARK_TINY: MarkGeometry =
\(markSource(.small, box: CGRect(x: 1, y: 1, width: 16, height: 16)));

"""
try! ts.write(toFile: "\(root)/src/components/logoMark.ts", atomically: true, encoding: .utf8)
print("Wrote icons to \(iconsDir), images to \(docsDir), and src/components/logoMark.ts")
