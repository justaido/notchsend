// Draws the app icon. Usage: swift tools/icon.swift
// Writes assets/AppIcon.icns and assets/icon.png.
import AppKit

func color(_ hex: Int, _ a: CGFloat = 1) -> NSColor {
    NSColor(srgbRed: CGFloat(hex >> 16 & 255) / 255, green: CGFloat(hex >> 8 & 255) / 255, blue: CGFloat(hex & 255) / 255, alpha: a)
}

/// All coordinates are on Apple's 1024 grid: an 824 body with a 100 margin.
func draw(_ px: Int) -> NSBitmapImageRep {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8, samplesPerPixel: 4,
                               hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let ctx = NSGraphicsContext.current!.cgContext
    ctx.scaleBy(x: CGFloat(px) / 1024, y: CGFloat(px) / 1024)

    let body = NSRect(x: 100, y: 100, width: 824, height: 824)
    let layer = CALayer()
    layer.frame = body
    layer.cornerRadius = 190
    layer.cornerCurve = .continuous
    layer.masksToBounds = true

    let back = CAGradientLayer()
    back.frame = layer.bounds
    back.colors = [color(0x6A3DF5).cgColor, color(0x2E7BFF).cgColor, color(0x5DB4FF).cgColor]
    back.locations = [0, 0.6, 1]
    back.startPoint = CGPoint(x: 0.5, y: 0); back.endPoint = CGPoint(x: 0.5, y: 1)
    layer.addSublayer(back)

    // The sheet, sliding up behind the tab.
    let w: CGFloat = 420, h: CGFloat = 540
    let sheet = CALayer()
    sheet.frame = NSRect(x: (824 - w) / 2, y: 128, width: w, height: h)
    sheet.cornerRadius = 52; sheet.cornerCurve = .continuous
    sheet.backgroundColor = NSColor.white.cgColor
    layer.addSublayer(sheet)

    // A chunky upward arrow stays readable at 16 px.
    let arrow = CAShapeLayer(); let p = CGMutablePath()
    p.move(to: CGPoint(x: w / 2, y: 108)); p.addLine(to: CGPoint(x: w / 2, y: 366))
    p.move(to: CGPoint(x: w / 2 - 110, y: 262)); p.addLine(to: CGPoint(x: w / 2, y: 372)); p.addLine(to: CGPoint(x: w / 2 + 110, y: 262))
    arrow.path = p; arrow.fillColor = nil; arrow.strokeColor = color(0x3B5BFA).cgColor
    arrow.lineWidth = 64; arrow.lineCap = .round; arrow.lineJoin = .round
    sheet.addSublayer(arrow)

    // The tab hangs from the top edge.
    let tab = CAShapeLayer(); let tw: CGFloat = 580, th: CGFloat = 196, r: CGFloat = 84
    let t = CGMutablePath(); let x0 = (824 - tw) / 2, y0 = 824 - th
    t.move(to: CGPoint(x: x0, y: 830)); t.addLine(to: CGPoint(x: x0, y: y0 + r))
    t.addArc(tangent1End: CGPoint(x: x0, y: y0), tangent2End: CGPoint(x: x0 + r, y: y0), radius: r)
    t.addLine(to: CGPoint(x: x0 + tw - r, y: y0))
    t.addArc(tangent1End: CGPoint(x: x0 + tw, y: y0), tangent2End: CGPoint(x: x0 + tw, y: y0 + r), radius: r)
    t.addLine(to: CGPoint(x: x0 + tw, y: 830)); t.closeSubpath()
    tab.path = t; tab.fillColor = color(0x10101C).cgColor
    layer.addSublayer(tab)

    ctx.translateBy(x: 100, y: 100)
    // render(in:) ignores the continuous curve, so clip to the same shape by hand.
    let mask = CGPath(roundedRect: layer.bounds, cornerWidth: 190, cornerHeight: 190, transform: nil)
    ctx.addPath(mask); ctx.clip()
    layer.cornerRadius = 0
    layer.render(in: ctx)
    NSGraphicsContext.restoreGraphicsState()
    return rep
}

let fm = FileManager.default
let set = fm.temporaryDirectory.appendingPathComponent("AppIcon.iconset")
try? fm.removeItem(at: set)
try! fm.createDirectory(at: set, withIntermediateDirectories: true)
for size in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let name = "icon_\(size)x\(size)\(scale == 2 ? "@2x" : "").png"
        try! draw(size * scale).representation(using: .png, properties: [:])!.write(to: set.appendingPathComponent(name))
    }
}
try! draw(512).representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: "assets/icon.png"))
let p = Process(); p.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
p.arguments = ["-c", "icns", set.path, "-o", "assets/AppIcon.icns"]
try! p.run(); p.waitUntilExit()
