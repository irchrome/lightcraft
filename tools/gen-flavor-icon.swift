#!/usr/bin/env swift
// Generate visually distinct macOS .icns and 512x512 Dock PNG icons for LightCraft IR
// side-by-side builds (`alpha`, `sam`, `super-blue`, `irchrome`, `mono`, `dev`) from the
// fork's clean-room `assets/app-icon/lightcraft-ir-1024.png` artwork.
//
// Usage:
//   swift tools/gen-flavor-icon.swift <flavor> <src-1024.png> <out-dir>

import AppKit
import CoreGraphics
import CoreImage
import Foundation

struct FlavorSpec {
    let badge: String
    let rgbGain: (CGFloat, CGFloat, CGFloat)
    let contrast: Double
    let monochrome: Bool
    let borderRGB: (CGFloat, CGFloat, CGFloat)
    let pillFillRGB: (CGFloat, CGFloat, CGFloat)
}

func specFor(_ flavor: String) -> FlavorSpec {
    switch flavor.lowercased() {
    case "alpha", "0.24-alpha", "0.24.0-ir.1-alpha.1", "0.23-alpha", "0.23.0-ir.1-alpha.1":
        return FlavorSpec(
            badge: "0.24\u{03B1}",
            rgbGain: (1.22, 0.96, 0.56),
            contrast: 1.08,
            monochrome: false,
            borderRGB: (0.961, 0.620, 0.043),   // Amber #F59E0B
            pillFillRGB: (0.471, 0.208, 0.059)  // Deep Amber #78350F
        )
    case "sam", "sam2", "sam3":
        return FlavorSpec(
            badge: "SAM",
            rgbGain: (0.42, 1.18, 0.82),
            contrast: 1.08,
            monochrome: false,
            borderRGB: (0.063, 0.725, 0.506),   // Emerald #10B981
            pillFillRGB: (0.024, 0.373, 0.275)  // #065F46
        )
    case "super-blue", "superblue", "sb":
        return FlavorSpec(
            badge: "SB",
            rgbGain: (0.38, 0.85, 1.32),
            contrast: 1.10,
            monochrome: false,
            borderRGB: (0.220, 0.741, 0.973),   // Electric Sky #38BDF8
            pillFillRGB: (0.118, 0.227, 0.541)  // Cobalt #1E3A8A
        )
    case "irchrome", "aerochrome", "chrome":
        return FlavorSpec(
            badge: "CHR",
            rgbGain: (1.32, 0.52, 0.64),
            contrast: 1.10,
            monochrome: false,
            borderRGB: (0.984, 0.443, 0.522),   // Aerochrome Coral #FB7185
            pillFillRGB: (0.624, 0.071, 0.224)  // Crimson #9F1239
        )
    case "mono", "monochrome":
        return FlavorSpec(
            badge: "MONO",
            rgbGain: (1.0, 1.0, 1.0),
            contrast: 1.24,
            monochrome: true,
            borderRGB: (0.894, 0.894, 0.906),   // Silver #E4E4E7
            pillFillRGB: (0.094, 0.094, 0.106)  // Zinc #18181B
        )
    case "uv", "ultraviolet":
        return FlavorSpec(
            badge: "UV",
            rgbGain: (0.78, 0.44, 1.38),
            contrast: 1.12,
            monochrome: false,
            borderRGB: (0.659, 0.333, 0.969),   // Ultraviolet #A855F7
            pillFillRGB: (0.298, 0.114, 0.584)  // Deep Violet #4C1D95
        )
    default:
        return FlavorSpec(
            badge: "DEV",
            rgbGain: (0.95, 0.58, 1.28),
            contrast: 1.08,
            monochrome: false,
            borderRGB: (0.753, 0.518, 0.988),   // Violet #C084FC
            pillFillRGB: (0.345, 0.110, 0.529)  // #581C87
        )
    }
}

guard CommandLine.arguments.count == 4 else {
    FileHandle.standardError.write(Data("usage: gen-flavor-icon.swift <flavor> <src-1024.png> <out-dir>\n".utf8))
    exit(2)
}

let flavor = CommandLine.arguments[1]
let srcPath = CommandLine.arguments[2]
let outDir = URL(fileURLWithPath: CommandLine.arguments[3], isDirectory: true)
let spec = specFor(flavor)

guard let baseCI = CIImage(contentsOf: URL(fileURLWithPath: srcPath)) else {
    FileHandle.standardError.write(Data("error: could not read source PNG at \(srcPath)\n".utf8))
    exit(1)
}

var filtered = baseCI
if let controls = CIFilter(name: "CIColorControls") {
    controls.setValue(filtered, forKey: kCIInputImageKey)
    controls.setValue(0.0, forKey: kCIInputSaturationKey)
    controls.setValue(spec.contrast, forKey: kCIInputContrastKey)
    if let out = controls.outputImage { filtered = out }
}
if !spec.monochrome, let matrix = CIFilter(name: "CIColorMatrix") {
    matrix.setValue(filtered, forKey: kCIInputImageKey)
    matrix.setValue(CIVector(x: spec.rgbGain.0, y: 0, z: 0, w: 0), forKey: "inputRVector")
    matrix.setValue(CIVector(x: 0, y: spec.rgbGain.1, z: 0, w: 0), forKey: "inputGVector")
    matrix.setValue(CIVector(x: 0, y: 0, z: spec.rgbGain.2, w: 0), forKey: "inputBVector")
    if let out = matrix.outputImage { filtered = out }
}

let ciContext = CIContext(options: [.useSoftwareRenderer: false])
guard let tintedCG = ciContext.createCGImage(filtered, from: baseCI.extent) else {
    FileHandle.standardError.write(Data("error: CoreImage failed to render icon\n".utf8))
    exit(1)
}

func renderMaster1024() -> CGImage {
    let size = 1024
    let cs = CGColorSpace(name: CGColorSpace.sRGB)!
    let ctx = CGContext(
        data: nil,
        width: size,
        height: size,
        bitsPerComponent: 8,
        bytesPerRow: 0,
        space: cs,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
    )!
    ctx.interpolationQuality = .high

    // Apple macOS icon grid: 824x824 body inside 1024x1024 canvas (100 px transparent margin).
    let bodyRect = CGRect(x: 100, y: 100, width: 824, height: 824)
    let bodyPath = CGPath(roundedRect: bodyRect, cornerWidth: 184, cornerHeight: 184, transform: nil)

    // Subtle drop shadow under the squircle.
    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -14), blur: 28, color: CGColor(red: 0, green: 0, blue: 0, alpha: 0.42))
    ctx.addPath(bodyPath)
    ctx.setFillColor(CGColor(red: 0.05, green: 0.05, blue: 0.06, alpha: 1.0))
    ctx.fillPath()
    ctx.restoreGState()

    // Draw tinted mantis artwork clipped to the squircle.
    ctx.saveGState()
    ctx.addPath(bodyPath)
    ctx.clip()
    ctx.draw(tintedCG, in: bodyRect)
    ctx.restoreGState()

    // Colored signature frame around the squircle so Dock icons pop immediately.
    ctx.saveGState()
    ctx.addPath(bodyPath.copy(strokingWithWidth: 20, lineCap: .round, lineJoin: .round, miterLimit: 4))
    ctx.setFillColor(CGColor(red: spec.borderRGB.0, green: spec.borderRGB.1, blue: spec.borderRGB.2, alpha: 0.96))
    ctx.fillPath()
    ctx.restoreGState()

    // High-contrast corner pill badge in the bottom-right (readable down to 32 px Dock size).
    let fontSize: CGFloat = spec.badge.count >= 4 ? 132 : 152
    let font = NSFont.systemFont(ofSize: fontSize, weight: .heavy)
    let attrs: [NSAttributedString.Key: Any] = [
        .font: font,
        .foregroundColor: NSColor.white,
        .kern: 3.0,
    ]
    let attrStr = NSAttributedString(string: spec.badge, attributes: attrs)
    let textSize = attrStr.size()
    let padX: CGFloat = 54
    let padY: CGFloat = 24
    let pillW = max(textSize.width + padX * 2, 300)
    let pillH = textSize.height + padY * 2
    let pillRect = CGRect(x: 944 - pillW, y: 78, width: pillW, height: pillH)
    let pillPath = CGPath(roundedRect: pillRect, cornerWidth: pillH * 0.48, cornerHeight: pillH * 0.48, transform: nil)

    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -8), blur: 18, color: CGColor(red: 0, green: 0, blue: 0, alpha: 0.65))
    ctx.addPath(pillPath)
    ctx.setFillColor(CGColor(red: spec.pillFillRGB.0, green: spec.pillFillRGB.1, blue: spec.pillFillRGB.2, alpha: 1.0))
    ctx.fillPath()
    ctx.restoreGState()

    ctx.saveGState()
    ctx.addPath(pillPath)
    ctx.setStrokeColor(CGColor(red: spec.borderRGB.0, green: spec.borderRGB.1, blue: spec.borderRGB.2, alpha: 1.0))
    ctx.setLineWidth(14)
    ctx.strokePath()
    ctx.restoreGState()

    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: false)
    let textOrigin = CGPoint(
        x: pillRect.midX - textSize.width * 0.5,
        y: pillRect.midY - textSize.height * 0.5
    )
    attrStr.draw(at: textOrigin)
    NSGraphicsContext.restoreGraphicsState()

    return ctx.makeImage()!
}

func writePNG(_ image: CGImage, size: Int, to url: URL) throws {
    let cs = CGColorSpace(name: CGColorSpace.sRGB)!
    let ctx = CGContext(
        data: nil,
        width: size,
        height: size,
        bitsPerComponent: 8,
        bytesPerRow: 0,
        space: cs,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
    )!
    ctx.interpolationQuality = .high
    ctx.draw(image, in: CGRect(x: 0, y: 0, width: size, height: size))
    let scaled = ctx.makeImage()!
    let rep = NSBitmapImageRep(cgImage: scaled)
    guard let data = rep.representation(using: .png, properties: [:]) else {
        throw NSError(domain: "gen-flavor-icon", code: 1, userInfo: [NSLocalizedDescriptionKey: "PNG encode failed"])
    }
    try data.write(to: url)
}

let fm = FileManager.default
try fm.createDirectory(at: outDir, withIntermediateDirectories: true)
let iconsetDir = outDir.appendingPathComponent("LightCraft.iconset", isDirectory: true)
try? fm.removeItem(at: iconsetDir)
try fm.createDirectory(at: iconsetDir, withIntermediateDirectories: true)

let master = renderMaster1024()
for s in [16, 32, 128, 256, 512] {
    try writePNG(master, size: s, to: iconsetDir.appendingPathComponent("icon_\(s)x\(s).png"))
    try writePNG(master, size: s * 2, to: iconsetDir.appendingPathComponent("icon_\(s)x\(s)@2x.png"))
}
try writePNG(master, size: 512, to: outDir.appendingPathComponent("LightCraft-window-icon.png"))

let proc = Process()
proc.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
proc.arguments = ["-c", "icns", "-o", outDir.appendingPathComponent("LightCraft.icns").path, iconsetDir.path]
try proc.run()
proc.waitUntilExit()
try? fm.removeItem(at: iconsetDir)
if proc.terminationStatus != 0 {
    FileHandle.standardError.write(Data("error: iconutil exited with \(proc.terminationStatus)\n".utf8))
    exit(proc.terminationStatus)
}
