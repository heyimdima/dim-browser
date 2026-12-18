// Renders Dim's app icon. Usage: swift scripts/make-icon.swift <out.iconset>
import AppKit

let out = URL(fileURLWithPath: CommandLine.arguments[1])
try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)

func render(_ px: Int) -> Data {
    let s = CGFloat(px)
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8,
                               samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                               colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    // macOS icon grid: ~10% margin, continuous-corner rounded square.
    let inset = s * 0.1, side = s - 2 * inset
    let rect = NSRect(x: inset, y: inset, width: side, height: side)
    let path = NSBezierPath(roundedRect: rect, xRadius: side * 0.225, yRadius: side * 0.225)
    NSGradient(starting: NSColor(srgbRed: 0.10, green: 0.11, blue: 0.14, alpha: 1),
               ending: NSColor(srgbRed: 0.04, green: 0.045, blue: 0.06, alpha: 1))!.draw(in: path, angle: -90)
    NSColor(white: 1, alpha: 0.08).setStroke(); path.lineWidth = max(1, s / 256); path.stroke()
    // Wordmark.
    let font = NSFont.systemFont(ofSize: side * 0.34, weight: .semibold)
    let text = NSAttributedString(string: "dim", attributes: [
        .font: font, .foregroundColor: NSColor(srgbRed: 0.84, green: 0.86, blue: 0.89, alpha: 1), .kern: -side * 0.012])
    let ts = text.size()
    let dot = side * 0.075
    let x = rect.midX - (ts.width + dot * 1.3) / 2
    let y = rect.midY - ts.height / 2 + side * 0.02
    text.draw(at: NSPoint(x: x, y: y))
    NSColor(srgbRed: 0.455, green: 0.655, blue: 1.0, alpha: 1).setFill()
    NSBezierPath(ovalIn: NSRect(x: x + ts.width + dot * 0.3, y: y + ts.height * 0.22, width: dot, height: dot)).fill()
    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])!
}

for base in [16, 32, 128, 256, 512] {
    try! render(base).write(to: out.appendingPathComponent("icon_\(base)x\(base).png"))
    try! render(base * 2).write(to: out.appendingPathComponent("icon_\(base)x\(base)@2x.png"))
}
