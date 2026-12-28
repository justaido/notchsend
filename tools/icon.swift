// Draws the app icon: a notch growing outward in layers of glass.
// Usage: swift tools/icon.swift   (writes assets/AppIcon.icns and assets/icon.png)
import AppKit
import SwiftUI

typealias Point = CGPoint
let space = CGColorSpace(name: CGColorSpace.sRGB)!
/// Apple's 1024 grid: an 824 body with a 100 margin.
let body: CGFloat = 824

func color(_ hex: Int, _ alpha: CGFloat = 1) -> CGColor {
    CGColor(srgbRed: CGFloat(hex >> 16 & 255) / 255, green: CGFloat(hex >> 8 & 255) / 255, blue: CGFloat(hex & 255) / 255, alpha: alpha)
}

/// A vertical gradient, first color at the bottom.
func fill(_ ctx: CGContext, _ colors: [CGColor], _ stops: [CGFloat], from bottom: CGFloat, to top: CGFloat) {
    let gradient = CGGradient(colorsSpace: space, colors: colors as CFArray, locations: stops)!
    ctx.drawLinearGradient(gradient, start: Point(x: 0, y: bottom), end: Point(x: 0, y: top),
                           options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
}

/// A shape hanging from the top edge, with corners that ease in like Apple's own.
func hanging(width: CGFloat, height: CGFloat, radius: CGFloat) -> CGPath {
    let left = (body - width) / 2, right = left + width, bottom = body - height
    let k = radius * 1.28, e = k * 0.36
    let p = CGMutablePath()
    p.move(to: Point(x: left, y: body + 4))
    p.addLine(to: Point(x: left, y: bottom + k))
    p.addCurve(to: Point(x: left + k, y: bottom), control1: Point(x: left, y: bottom + e), control2: Point(x: left + e, y: bottom))
    p.addLine(to: Point(x: right - k, y: bottom))
    p.addCurve(to: Point(x: right, y: bottom + k), control1: Point(x: right - e, y: bottom), control2: Point(x: right, y: bottom + e))
    p.addLine(to: Point(x: right, y: body + 4))
    p.closeSubpath()
    return p
}

struct Layer {
    var bottom, top, shadow: CGColor
    var blur, rim: CGFloat
}

/// One pane of glass: soft shadow, gradient, and a thin light along the lower edge.
func pane(_ ctx: CGContext, _ path: CGPath, _ layer: Layer) {
    let low = path.boundingBox.minY
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -layer.blur * 0.35), blur: layer.blur, color: layer.shadow)
    ctx.beginTransparencyLayer(auxiliaryInfo: nil)
    ctx.addPath(path); ctx.clip()
    fill(ctx, [layer.bottom, layer.top], [0, 1], from: low, to: body)
    ctx.endTransparencyLayer()
    ctx.restoreGState()

    ctx.saveGState()
    ctx.addPath(path); ctx.clip()
    ctx.addPath(path.copy(strokingWithWidth: 7, lineCap: .round, lineJoin: .round, miterLimit: 1)); ctx.clip()
    fill(ctx, [color(0xFFFFFF, layer.rim), color(0xFFFFFF, layer.rim * 0.35), color(0xFFFFFF, 0)], [0, 0.4, 1], from: low, to: body)
    ctx.restoreGState()
}

func draw(_ px: Int) -> CGImage {
    let ctx = CGContext(data: nil, width: px, height: px, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    if px < 1024 { // Shadows don't scale with the context, so shrink the large drawing.
        ctx.interpolationQuality = .high
        ctx.draw(draw(1024), in: CGRect(x: 0, y: 0, width: px, height: px))
        return ctx.makeImage()!
    }
    ctx.translateBy(x: 100, y: 100)
    ctx.addPath(RoundedRectangle(cornerRadius: 190, style: .continuous).path(in: CGRect(x: 0, y: 0, width: body, height: body)).cgPath)
    ctx.clip()
    fill(ctx, [color(0xBCC6E2), color(0xE6EBF7), color(0xFFFFFF)], [0, 0.6, 1], from: 0, to: body)

    // Each step out adds 44 to the sides and corners, and 96 below.
    pane(ctx, hanging(width: 736, height: 360, radius: 164),
         Layer(bottom: color(0xB3ACFF, 0.72), top: color(0x9FC6FF, 0.62), shadow: color(0x4A4FA8, 0.28), blur: 64, rim: 1))
    pane(ctx, hanging(width: 648, height: 264, radius: 120),
         Layer(bottom: color(0x7560FF, 0.95), top: color(0x4FA0FF, 0.9), shadow: color(0x4038B0, 0.42), blur: 54, rim: 0.7))
    pane(ctx, hanging(width: 560, height: 168, radius: 76),
         Layer(bottom: color(0x2B2478), top: color(0x17174A), shadow: color(0x1A1670, 0.55), blur: 42, rim: 0.5))
    return ctx.makeImage()!
}

func save(_ image: CGImage, to url: URL) throws {
    try NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])!.write(to: url)
}

let files = FileManager.default
let set = files.temporaryDirectory.appendingPathComponent("AppIcon.iconset")
try? files.removeItem(at: set)
try files.createDirectory(at: set, withIntermediateDirectories: true)
for size in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let name = "icon_\(size)x\(size)\(scale == 2 ? "@2x" : "").png"
        try save(draw(size * scale), to: set.appendingPathComponent(name))
    }
}
try save(draw(512), to: URL(fileURLWithPath: "assets/icon.png"))
let iconutil = Process()
iconutil.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
iconutil.arguments = ["-c", "icns", set.path, "-o", "assets/AppIcon.icns"]
try iconutil.run()
iconutil.waitUntilExit()
