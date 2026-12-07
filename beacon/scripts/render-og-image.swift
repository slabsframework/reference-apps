// Renders the 1200x630 Open Graph card served as `assets/og-image.png`.
//
// macOS only (AppKit). From `beacon/`:
//
//     swift scripts/render-og-image.swift assets/og-image.png
//
// The card is static, so it must stay true whatever the live status is.
// Do not put an up/down verdict on it.

import AppKit
import CoreGraphics
import Foundation

let width = 1200
let height = 630

guard let rep = NSBitmapImageRep(
    bitmapDataPlanes: nil,
    pixelsWide: width,
    pixelsHigh: height,
    bitsPerSample: 8,
    samplesPerPixel: 4,
    hasAlpha: true,
    isPlanar: false,
    colorSpaceName: .deviceRGB,
    bytesPerRow: 0,
    bitsPerPixel: 0
) else {
    fatalError("Could not allocate bitmap")
}

NSGraphicsContext.saveGraphicsState()
guard let baseCtx = NSGraphicsContext(bitmapImageRep: rep) else {
    fatalError("Could not create graphics context")
}
let ctx = baseCtx.cgContext
// Flip coordinate system to top-left origin AND inform NSGraphicsContext so NSAttributedString renders right-side up
ctx.translateBy(x: 0, y: CGFloat(height))
ctx.scaleBy(x: 1, y: -1)
NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: true)

func color(_ hex: UInt32, alpha: CGFloat = 1.0) -> CGColor {
    let r = CGFloat((hex >> 16) & 0xFF) / 255.0
    let g = CGFloat((hex >> 8) & 0xFF) / 255.0
    let b = CGFloat(hex & 0xFF) / 255.0
    return CGColor(red: r, green: g, blue: b, alpha: alpha)
}

func nsColor(_ hex: UInt32, alpha: CGFloat = 1.0) -> NSColor {
    let r = CGFloat((hex >> 16) & 0xFF) / 255.0
    let g = CGFloat((hex >> 8) & 0xFF) / 255.0
    let b = CGFloat(hex & 0xFF) / 255.0
    return NSColor(red: r, green: g, blue: b, alpha: alpha)
}

// 1. Background canvas (#090b10)
ctx.setFillColor(color(0x090b10))
ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))

// Subtle radial glows matching Beacon Probes hero CSS
let colorSpace = CGColorSpaceCreateDeviceRGB()
if let greenGrad = CGGradient(
    colorsSpace: colorSpace,
    colors: [color(0x10b981, alpha: 0.22), color(0x10b981, alpha: 0.0)] as CFArray,
    locations: [0.0, 1.0]
) {
    ctx.drawRadialGradient(
        greenGrad,
        startCenter: CGPoint(x: 240, y: 80),
        startRadius: 0,
        endCenter: CGPoint(x: 240, y: 80),
        endRadius: 560,
        options: []
    )
}
if let blueGrad = CGGradient(
    colorsSpace: colorSpace,
    colors: [color(0x38bdf8, alpha: 0.14), color(0x38bdf8, alpha: 0.0)] as CFArray,
    locations: [0.0, 1.0]
) {
    ctx.drawRadialGradient(
        blueGrad,
        startCenter: CGPoint(x: 1020, y: 580),
        startRadius: 0,
        endCenter: CGPoint(x: 1020, y: 580),
        endRadius: 460,
        options: []
    )
}

// 2. Main surface frame
let cardRect = CGRect(x: 48, y: 48, width: 1104, height: 534)
let cardPath = CGPath(roundedRect: cardRect, cornerWidth: 28, cornerHeight: 28, transform: nil)
ctx.addPath(cardPath)
ctx.setFillColor(color(0x10131a, alpha: 0.88))
ctx.fillPath()

ctx.addPath(cardPath)
ctx.setStrokeColor(color(0xffffff, alpha: 0.11))
ctx.setLineWidth(1.5)
ctx.strokePath()

// 3. Beacon Probes emblem (matching assets/icon.svg)
let iconRect = CGRect(x: 104, y: 104, width: 64, height: 64)
let iconPath = CGPath(roundedRect: iconRect, cornerWidth: 16, cornerHeight: 16, transform: nil)
ctx.addPath(iconPath)
ctx.setFillColor(color(0x0b1120))
ctx.fillPath()
ctx.addPath(iconPath)
ctx.setStrokeColor(color(0x34d399, alpha: 0.35))
ctx.setLineWidth(1.5)
ctx.strokePath()

let cx = iconRect.midX
let cy = iconRect.midY
ctx.setStrokeColor(color(0x34d399, alpha: 1.0))
ctx.setLineWidth(3.6)
ctx.setLineCap(.round)
// Inner arcs
ctx.addArc(center: CGPoint(x: cx, y: cy), radius: 13, startAngle: -.pi * 0.25, endAngle: .pi * 0.25, clockwise: false)
ctx.strokePath()
ctx.addArc(center: CGPoint(x: cx, y: cy), radius: 13, startAngle: .pi * 0.75, endAngle: .pi * 1.25, clockwise: false)
ctx.strokePath()
// Outer arcs
ctx.setStrokeColor(color(0x34d399, alpha: 0.5))
ctx.addArc(center: CGPoint(x: cx, y: cy), radius: 22, startAngle: -.pi * 0.25, endAngle: .pi * 0.25, clockwise: false)
ctx.strokePath()
ctx.addArc(center: CGPoint(x: cx, y: cy), radius: 22, startAngle: .pi * 0.75, endAngle: .pi * 1.25, clockwise: false)
ctx.strokePath()
// Center dot
ctx.setFillColor(color(0x34d399, alpha: 1.0))
ctx.fillEllipse(in: CGRect(x: cx - 5.5, y: cy - 5.5, width: 11, height: 11))

// Brand name next to icon
let brandAttrs: [NSAttributedString.Key: Any] = [
    .font: NSFont.systemFont(ofSize: 28, weight: .semibold),
    .foregroundColor: nsColor(0xf4f4f5),
    .kern: -0.5,
]
NSAttributedString(string: "Beacon Probes", attributes: brandAttrs)
    .draw(at: CGPoint(x: 186, y: 118))

// Top-right "live" badge, styled like the dashboard's `.pill-info` Live badge.
// It labels the feature instead of reporting a status, so it is correct during outages too.
let pillAttrs: [NSAttributedString.Key: Any] = [
    .font: NSFont.systemFont(ofSize: 16, weight: .medium),
    .foregroundColor: nsColor(0x38bdf8),
]
let pillText = NSAttributedString(string: "Live status updates", attributes: pillAttrs)
let pillTextSize = pillText.size()
let pillWidth = 22 + 10 + 12 + pillTextSize.width + 22
let pillRect = CGRect(x: 1096 - pillWidth, y: 114, width: pillWidth, height: 42)
let pillPath = CGPath(roundedRect: pillRect, cornerWidth: 21, cornerHeight: 21, transform: nil)
ctx.addPath(pillPath)
ctx.setFillColor(color(0x38bdf8, alpha: 0.16))
ctx.fillPath()
ctx.addPath(pillPath)
ctx.setStrokeColor(color(0x38bdf8, alpha: 0.34))
ctx.setLineWidth(1.2)
ctx.strokePath()

ctx.setFillColor(color(0x38bdf8))
ctx.fillEllipse(in: CGRect(x: pillRect.minX + 22, y: 130, width: 10, height: 10))
pillText.draw(at: CGPoint(x: pillRect.minX + 44, y: 125))

// 4. Main headline
let h1Attrs: [NSAttributedString.Key: Any] = [
    .font: NSFont.systemFont(ofSize: 64, weight: .bold),
    .foregroundColor: nsColor(0xfafafa),
    .kern: -2.0,
]
NSAttributedString(string: "Uptime monitoring", attributes: h1Attrs)
    .draw(at: CGPoint(x: 104, y: 204))

let h1MutedAttrs: [NSAttributedString.Key: Any] = [
    .font: NSFont.systemFont(ofSize: 62, weight: .semibold),
    .foregroundColor: nsColor(0xa1a1aa),
    .kern: -1.8,
]
NSAttributedString(string: "on a live status page", attributes: h1MutedAttrs)
    .draw(at: CGPoint(x: 104, y: 274))

// 5. Concise value prop
let subAttrs: [NSAttributedString.Key: Any] = [
    .font: NSFont.systemFont(ofSize: 23, weight: .regular),
    .foregroundColor: nsColor(0xd4d4d8),
]
let subStyle = NSMutableParagraphStyle()
subStyle.lineSpacing = 6
var subFullAttrs = subAttrs
subFullAttrs[.paragraphStyle] = subStyle
NSAttributedString(
    string: "Scheduled 60-second HTTP checks, public uptime history, and email or signed webhook alerts. Hosted or self-hosted.",
    attributes: subFullAttrs
).draw(in: CGRect(x: 104, y: 368, width: 960, height: 76))

// 6. Decorative 46-bar uptime strip above the footer
let stripY: CGFloat = 460
let barCount = 46
let barW: CGFloat = 14
let barGap: CGFloat = 7.7
for i in 0..<barCount {
    let bx = 104 + CGFloat(i) * (barW + barGap)
    let barRect = CGRect(x: bx, y: stripY, width: barW, height: 26)
    let barPath = CGPath(roundedRect: barRect, cornerWidth: 4, cornerHeight: 4, transform: nil)
    ctx.addPath(barPath)
    if i == 31 {
        ctx.setFillColor(color(0xf59e0b, alpha: 0.85))
    } else {
        ctx.setFillColor(color(0x10b981, alpha: 0.82))
    }
    ctx.fillPath()
}

// 7. Bottom row: feature chips + domain
let chips = ["60s HTTP checks", "Live SSE stream", "Open-source MIT"]
let chipAttrs: [NSAttributedString.Key: Any] = [
    .font: NSFont.monospacedSystemFont(ofSize: 15, weight: .medium),
    .foregroundColor: nsColor(0xe4e4e7),
]
var chipX: CGFloat = 104
for label in chips {
    let textSize = NSAttributedString(string: label, attributes: chipAttrs).size()
    let rect = CGRect(x: chipX, y: 512, width: textSize.width + 28, height: 34)
    let path = CGPath(roundedRect: rect, cornerWidth: 8, cornerHeight: 8, transform: nil)
    ctx.addPath(path)
    ctx.setFillColor(color(0xffffff, alpha: 0.06))
    ctx.fillPath()
    ctx.addPath(path)
    ctx.setStrokeColor(color(0xffffff, alpha: 0.12))
    ctx.setLineWidth(1)
    ctx.strokePath()
    NSAttributedString(string: label, attributes: chipAttrs)
        .draw(at: CGPoint(x: chipX + 14, y: 519))
    chipX += rect.width + 12
}

let domainAttrs: [NSAttributedString.Key: Any] = [
    .font: NSFont.monospacedSystemFont(ofSize: 18, weight: .medium),
    .foregroundColor: nsColor(0x34d399),
]
let domainText = NSAttributedString(string: "beaconprobes.com", attributes: domainAttrs)
let domainSize = domainText.size()
domainText.draw(at: CGPoint(x: 1096 - domainSize.width, y: 518))

NSGraphicsContext.restoreGraphicsState()

guard let pngData = rep.representation(using: .png, properties: [:]) else {
    fatalError("Failed to encode PNG")
}

let outPath = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "assets/og-image.png"
try pngData.write(to: URL(fileURLWithPath: outPath))
print("Wrote \(outPath) (\(pngData.count) bytes)")
