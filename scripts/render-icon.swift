// Run from the project root with "swift scripts/render-icon.swift".
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

let base = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
let catalog = base.appendingPathComponent("native/apple/Spoke/Resources.xcassets")
let output = catalog.appendingPathComponent("AppIcon.appiconset")
try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
let info: [String: Any] = ["author": "xcode", "version": 1]
let space = CGColorSpace(name: CGColorSpace.sRGB)!
func ink(_ hex: String) -> CGColor {
    let number = Int(hex, radix: 16)!
    func component(_ shift: Int) -> CGFloat { CGFloat((number >> shift) & 255) / 255 }
    return CGColor(srgbRed: component(16), green: component(8), blue: component(0), alpha: 1)
}

let top = "ED593A", bottom = "C23322"
let page = "FFFDF6", reverse = "FFB590", fold = "FFE3C9"
typealias Layer = (String, String)
let mark: [Layer] = [
    (reverse, "M 10 23 L 30 11 Q 32 10 34 11 L 54 20 L 30 34 Z"),
    (page, "M 15 25.75 L 14 21 Q 13 17 17 16 L 42 10 Q 46 9 47 13 L 49 22.92 L 30 34 Z"),
    (fold, "M 10 27 L 30 38 L 54 24 L 54 44 Q 54 49 49 49 L 15 49 Q 10 49 10 44 Z"),
    (page, "M 11 47 L 54 24 L 54 44 Q 54 49 49 49 L 15 49 Q 12 49 11 47 Z"),
    (bottom, "M 21 20 L 37 16 L 37.5 18.5 L 21.5 22.5 Z")
]

func draw(_ layers: [Layer], on ctx: CGContext) {
    let gradient = CGGradient(colorsSpace: space, colors: [ink(top), ink(bottom)] as CFArray, locations: [0, 1])!
    ctx.drawLinearGradient(gradient, start: .zero, end: .init(x: 0, y: 64), options: [])
    for (color, data) in layers {
        var parts = data.split(separator: " ").makeIterator()
        func point() -> CGPoint {
            CGPoint(x: Double(parts.next()!)!, y: Double(parts.next()!)!)
        }
        while let op = parts.next() {
            switch op {
            case "M": ctx.move(to: point())
            case "L": ctx.addLine(to: point())
            case "Q":
                let control = point()
                ctx.addQuadCurve(to: point(), control: control)
            case "Z": ctx.closePath()
            default: fatalError("Invalid path")
            }
        }
        ctx.setFillColor(ink(color))
        ctx.fillPath()
    }
}

enum Platform { case mac, mobile, windows }

func png(size: Int, platform: Platform) -> Data {
    let mode: CGImageAlphaInfo = platform == .mobile ? .noneSkipLast : .premultipliedLast
    let context = CGContext(data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0,
                            space: space, bitmapInfo: mode.rawValue)!
    context.translateBy(x: 0, y: CGFloat(size))
    context.scaleBy(x: CGFloat(size) / 64, y: -CGFloat(size) / 64)
    if platform != .mobile {
        if platform == .mac {
            context.translateBy(x: 6, y: 6)
            context.scaleBy(x: 52.0 / 64, y: 52.0 / 64)
        }
        let outline = CGPath(roundedRect: .init(x: 0, y: 0, width: 64, height: 64),
                             cornerWidth: 14, cornerHeight: 14, transform: nil)
        if platform == .mac {
            context.saveGState()
            context.setShadow(offset: .init(width: 0, height: -0.75), blur: 1.8, color: CGColor(gray: 0, alpha: 0.28))
            context.addPath(outline)
            context.fillPath()
            context.restoreGState()
        }
        context.addPath(outline)
        context.clip()
    }
    // The small line of writing would be less than a pixel across.
    draw(size < 32 ? Array(mark.dropLast()) : mark, on: context)
    let data = NSMutableData()
    let destination = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil)!
    CGImageDestinationAddImage(destination, context.makeImage()!, nil)
    precondition(CGImageDestinationFinalize(destination))
    return data as Data
}

var images = [[String: String]]()
for size in [16,32,128,256,512] {
    for scale in [1,2] {
        let name = "Spoke-\(size)@\(scale)x.png"
        try png(size: size * scale, platform: .mac).write(to: output.appendingPathComponent(name))
        images.append(["size": "\(size)x\(size)", "scale": "\(scale)x", "idiom": "mac", "filename": name])
    }
}
try png(size: 1024, platform: .mobile).write(to: output.appendingPathComponent("Spoke-Mobile.png"))
images.append(["size":"1024x1024", "idiom":"universal", "platform":"ios", "filename":"Spoke-Mobile.png"])
for (path, object) in [(catalog, ["info": info] as [String:Any]), (output, ["images": images, "info":info])] {
    try JSONSerialization.data(withJSONObject: object, options: [.prettyPrinted,.sortedKeys])
        .write(to: path.appendingPathComponent("Contents.json"))
}

// ICO stores one directory entry per size followed by the PNG payloads.
let sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
let pictures = sizes.map { png(size: $0, platform: .windows) }
var ico = Data()
func append<T: FixedWidthInteger>(_ value: T) {
    withUnsafeBytes(of: value.littleEndian) { ico.append(contentsOf: $0) }
}
append(UInt16(0))
append(UInt16(1))
append(UInt16(pictures.count))
var offset = 6 + 16 * pictures.count
for (size, picture) in zip(sizes, pictures) {
    let dimension = UInt8(truncatingIfNeeded: size)
    ico.append(contentsOf: [dimension, dimension, 0, 0])
    append(UInt16(1))
    append(UInt16(32))
    append(UInt32(picture.count))
    append(UInt32(offset))
    offset += picture.count
}
for picture in pictures { ico.append(picture) }
try ico.write(to: base.appendingPathComponent("native/windows/Desktop/Spoke.ico"))

func write(_ source: String, to path: String) throws {
    try (source + "\n").write(to: base.appendingPathComponent(path), atomically: true, encoding: .utf8)
}

let paths = mark.map { color, path in
    "  <path fill=\"#\(color)\" d=\"\(path)\"/>"
}.joined(separator: "\n")
let svg = """
<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64">
  <defs>
    <linearGradient id="ground" x1="0" y1="0" x2="0" y2="1">
      <stop stop-color="#\(top)"/>
      <stop offset="1" stop-color="#\(bottom)"/>
    </linearGradient>
  </defs>
  <rect width="64" height="64" rx="14" fill="url(#ground)"/>
\(paths)
</svg>
"""
try write(svg, to: "assets/icon.svg")

let emblem = catalog.appendingPathComponent("Emblem.imageset")
try FileManager.default.createDirectory(at: emblem, withIntermediateDirectories: true)
try (svg + "\n").write(to: emblem.appendingPathComponent("Emblem.svg"), atomically: true, encoding: .utf8)
let emblemInfo: [String: Any] = [
    "images": [["filename": "Emblem.svg", "idiom": "universal"]],
    "info": info,
    "properties": ["preserves-vector-representation": true, "template-rendering-intent": "original"] as [String: Any]
]
try JSONSerialization.data(withJSONObject: emblemInfo, options: [.prettyPrinted, .sortedKeys])
    .write(to: emblem.appendingPathComponent("Contents.json"))

// Place all corners of the letter inside Android's central 66 dp safe circle.
let drawable = "native/android/app/src/main/res/drawable"
let elements = mark.map { color, path in
    "        <path android:fillColor=\"#\(color)\" android:pathData=\"\(path)\" />"
}.joined(separator: "\n")
try write("""
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="108dp" android:height="108dp" android:viewportWidth="108" android:viewportHeight="108">
    <group android:translateX="18" android:translateY="18" android:scaleX="1.125" android:scaleY="1.125">
\(elements)
    </group>
</vector>
""", to: "\(drawable)/icon_foreground.xml")
try write("""
<vector xmlns:android="http://schemas.android.com/apk/res/android" xmlns:aapt="http://schemas.android.com/aapt"
    android:width="108dp" android:height="108dp" android:viewportWidth="108" android:viewportHeight="108">
    <path android:pathData="M0,0H108V108H0Z">
        <aapt:attr name="android:fillColor">
            <gradient android:type="linear" android:startX="54" android:startY="18" android:endX="54" android:endY="90"
                android:startColor="#\(top)" android:endColor="#\(bottom)" />
        </aapt:attr>
    </path>
</vector>
""", to: "\(drawable)/icon_background.xml")
