// Renders Dim's icon, everywhere it is used, from resources/mac/blob.png: a
// pool of ink on night blue, poured with Dim's own ink.
// Usage: swift scripts/make-icon.swift   (from the top folder)
import AppKit

let art = NSBitmapImageRep(data: try! Data(contentsOf: URL(fileURLWithPath: "resources/mac/blob.png")))!
let night = (top: NSColor(srgbRed: 0.088, green: 0.097, blue: 0.202, alpha: 1),
             bottom: NSColor(srgbRed: 0.069, green: 0.076, blue: 0.159, alpha: 1))

/// `margin`: the empty edge macOS wants around an icon, as a part of its side.
/// `corner`: how round the square is. `zoom`: how much larger the blob is.
func icon(_ px: Int, margin: CGFloat = 0.1, corner: CGFloat = 0.225, zoom: CGFloat = 1) -> Data {
    let s = CGFloat(px)
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8,
                               samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                               colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    rep.size = NSSize(width: px, height: px)
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    NSGraphicsContext.current!.imageInterpolation = .high
    let side = s * (1 - 2 * margin)
    let rect = NSRect(x: s * margin, y: s * margin, width: side, height: side)
    let path = NSBezierPath(roundedRect: rect, xRadius: side * corner, yRadius: side * corner)
    path.addClip()
    NSGradient(starting: night.top, ending: night.bottom)!.draw(in: rect, angle: -90)
    art.draw(in: rect.insetBy(dx: side * (1 - zoom) / 2, dy: side * (1 - zoom) / 2), from: .zero,
             operation: .sourceOver, fraction: 1, respectFlipped: false, hints: [.interpolation: NSImageInterpolation.high.rawValue])
    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])!
}

let set = FileManager.default.temporaryDirectory.appendingPathComponent("dim-\(getpid()).iconset")
try! FileManager.default.createDirectory(at: set, withIntermediateDirectories: true)
// Where the icon is small, the blob takes more of it. There is nothing under
// 64 pixels: macOS takes those for an old kind of icon and puts them in a gray
// frame, but makes good ones itself from the next size up.
try! icon(64, zoom: 1.22).write(to: set.appendingPathComponent("icon_32x32@2x.png"))
for base in [128, 256, 512] {
    try! icon(base, zoom: 1.08).write(to: set.appendingPathComponent("icon_\(base)x\(base).png"))
    try! icon(base * 2, zoom: 1.08).write(to: set.appendingPathComponent("icon_\(base)x\(base)@2x.png"))
}
let pack = try! Process.run(URL(fileURLWithPath: "/usr/bin/iconutil"), arguments: ["-c", "icns", set.path, "-o", "resources/mac/dim.icns"])
pack.waitUntilExit()
try! FileManager.default.removeItem(at: set)
// The website: a browser tab, and a phone's home screen (which rounds it itself).
try! icon(64, margin: 0, zoom: 1.25).write(to: URL(fileURLWithPath: "site/favicon.png"))
try! icon(180, margin: 0, corner: 0).write(to: URL(fileURLWithPath: "site/apple-touch-icon.png"))
exit(pack.terminationStatus)
