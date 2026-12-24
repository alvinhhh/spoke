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
let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!
func rgb(_ r: CGFloat, _ g: CGFloat, _ b: CGFloat) -> CGColor {
    CGColor(srgbRed: r / 255, green: g / 255, blue: b / 255, alpha: 1)
}

func icon(size: Int, mac: Bool, name: String) {
    let format = mac ? CGImageAlphaInfo.premultipliedLast : .noneSkipLast
    let ctx = CGContext(data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0,
                        space: colorSpace, bitmapInfo: format.rawValue)!
    ctx.translateBy(x: 0, y: CGFloat(size))
    ctx.scaleBy(x: CGFloat(size) / 64, y: -CGFloat(size) / 64)
    if mac {
        ctx.translateBy(x: 6, y: 6)
        ctx.scaleBy(x: 52.0 / 64, y: 52.0 / 64)
        let outline = CGPath(roundedRect: .init(x: 0, y: 0, width: 64, height: 64),
                             cornerWidth: 14, cornerHeight: 14, transform: nil)
        ctx.saveGState()
        ctx.setShadow(offset: .init(width: 0, height: -0.75), blur: 1.8, color: CGColor(gray: 0, alpha: 0.28))
        ctx.addPath(outline)
        ctx.fillPath()
        ctx.restoreGState()
        ctx.addPath(outline)
        ctx.clip()
    }
    let stops = [rgb(10,135,133), rgb(0,79,92)]
    let gradient = CGGradient(colorsSpace: colorSpace, colors: stops as CFArray, locations: [0,1])!
    ctx.drawLinearGradient(gradient, start: .zero, end: .init(x: 64, y: 64), options: [])
    ctx.setFillColor(rgb(178,250,222))
    ctx.move(to: .init(x:15, y:17))
    ctx.addLine(to: .init(x:49, y:17))
    ctx.addLine(to: .init(x:32, y:30))
    ctx.closePath()
    ctx.fillPath()
    ctx.setFillColor(rgb(255,255,255))
    ctx.move(to: .init(x:13, y:22))
    ctx.addLine(to: .init(x:32, y:36))
    ctx.addLine(to: .init(x:51, y:22))
    ctx.addLine(to: .init(x:51, y:42))
    ctx.addQuadCurve(to: .init(x:46, y:47), control: .init(x:51, y:47))
    ctx.addLine(to: .init(x:18, y:47))
    ctx.addQuadCurve(to: .init(x:13, y:42), control: .init(x:13, y:47))
    ctx.closePath()
    ctx.fillPath()
    let image = ctx.makeImage()!
    let dest = CGImageDestinationCreateWithURL(output.appendingPathComponent(name) as CFURL, UTType.png.identifier as CFString, 1, nil)!
    CGImageDestinationAddImage(dest, image, nil)
    precondition(CGImageDestinationFinalize(dest))
}
var images = [[String: String]]()
for size in [16,32,128,256,512] {
    for scale in [1,2] {
        let name = "Spoke-\(size)@\(scale)x.png"
        icon(size: size * scale, mac: true, name: name)
        images.append(["size": "\(size)x\(size)", "scale": "\(scale)x", "idiom": "mac", "filename": name])
    }
}
icon(size: 1024, mac: false, name: "Spoke-Mobile.png")
images.append(["size":"1024x1024", "idiom":"universal", "platform":"ios", "filename":"Spoke-Mobile.png"])
for (path, object) in [(catalog, ["info": info] as [String:Any]), (output, ["images": images, "info":info])] {
    try JSONSerialization.data(withJSONObject: object, options: [.prettyPrinted,.sortedKeys])
        .write(to: path.appendingPathComponent("Contents.json"))
}
