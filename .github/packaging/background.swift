import AppKit

// Finder uses points for the icon locations. Provide both standard and Retina artwork.
let size = NSSize(width: 520, height: 270)
let image = NSImage(size: size)
for scale in [1, 2] {
    let bitmap = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: 520 * scale, pixelsHigh: 270 * scale,
        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    bitmap.size = size
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
    NSColor.white.setFill()
    NSRect(origin: .zero, size: size).fill()

    let blue = NSColor(srgbRed: 0.016, green: 0.72, blue: 1, alpha: 1)
    blue.setFill()
    NSBezierPath(ovalIn: NSRect(x: 183, y: 149, width: 8, height: 8)).fill()
    let arrow = CGMutablePath()
    arrow.move(to: CGPoint(x: 204, y: 153))
    arrow.addLine(to: CGPoint(x: 328, y: 153))
    arrow.move(to: CGPoint(x: 314, y: 167))
    arrow.addLine(to: CGPoint(x: 328, y: 153))
    arrow.addLine(to: CGPoint(x: 314, y: 139))
    let outline = arrow.copy(strokingWithWidth: 4, lineCap: .round, lineJoin: .round, miterLimit: 1)
    NSGradient(colors: [
        blue, NSColor(srgbRed: 0.32, green: 0.33, blue: 1, alpha: 1),
        NSColor(srgbRed: 0.74, green: 0.32, blue: 1, alpha: 1)
    ])!.draw(in: NSBezierPath(cgPath: outline), angle: 0)

    let hint = NSAttributedString(string: "CueThread를 응용 프로그램 폴더로 드래그하세요.", attributes: [
        .font: NSFont.systemFont(ofSize: 13),
        .foregroundColor: NSColor(srgbRed: 0.38, green: 0.39, blue: 0.45, alpha: 1)
    ])
    hint.draw(at: NSPoint(x: (size.width - hint.size().width) / 2, y: 29))
    NSGraphicsContext.restoreGraphicsState()
    image.addRepresentation(bitmap)
}
try image.tiffRepresentation(using: .lzw, factor: 1)!.write(to: URL(fileURLWithPath: CommandLine.arguments[1]))
