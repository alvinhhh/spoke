import AppKit
import XCTest
@testable import Spoke

final class ReaderImagesTests: XCTestCase {
    func testOnlyVisibleMessageBodiesCanStartRemoteRequests() {
        let body = CGSize(width: 320, height: 200)
        func visible(_ y: CGFloat) -> Bool {
            ReaderImagePolicy.onScreen(size: body, viewport: CGRect(x: 0, y: y, width: 340, height: 600))
        }
        XCTAssertFalse(ReaderImagePolicy.onScreen(size: body, viewport: nil))
        XCTAssertFalse(ReaderImagePolicy.onScreen(size: .zero, viewport: .infinite))
        XCTAssertFalse(visible(-600))
        XCTAssertTrue(visible(-599))
        XCTAssertTrue(visible(0))
        XCTAssertTrue(visible(199))
        XCTAssertFalse(visible(200))
    }

    private func raster(width: Int, height: Int) throws -> Data {
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: height,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        return try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
    }

    func testDecoderRejectsSinglePixelsAndScalesToBudget() throws {
        XCTAssertNil(ReaderPicture.decode(Data("<svg/>".utf8), maxPixels: 100))
        XCTAssertNil(ReaderPicture.decode(try raster(width: 1, height: 1), maxPixels: 100))
        let bytes = try raster(width: 72, height: 56)
        XCTAssertNil(ReaderPicture.decode(bytes, maxPixels: 0))
        let decoded = try XCTUnwrap(ReaderPicture.decode(bytes, maxPixels: 400))
        XCTAssertLessThanOrEqual(decoded.width * decoded.height, 400)
        XCTAssertGreaterThan(decoded.width, decoded.height)
    }

    @MainActor
    func testUTF16PlacementDoesNotSplitEmojiOrLinks() throws {
        let bitmap = try XCTUnwrap(ReaderPicture.decode(try raster(width: 16, height: 16), maxPixels: 400))
        let link = "https://docs.example.com/receipt"
        let body = "📦 " + link
        let text = NSMutableAttributedString(string: body)
        text.addAttribute(.reviewedLink, value: "check", range: (body as NSString).range(of: link))
        let images = [1, 2, 9, Int.max, -1].enumerated().map { index, offset in
            ReaderPicture(index: index, item: .init(offset: offset, alt: "Box", remote: false), bitmap: bitmap)
        }
        ReaderPicture.insert(images, into: text, width: 360)
        XCTAssertEqual(text.length, body.utf16.count + 1)
        XCTAssertNotNil(text.attribute(.attachment, at: 2, effectiveRange: nil))
        let range = (text.string as NSString).range(of: link)
        XCTAssertEqual(range.location, 4)
        XCTAssertEqual(text.attribute(.reviewedLink, at: 4, effectiveRange: nil) as? String, "check")
        XCTAssertNil(text.attribute(.link, at: 4, effectiveRange: nil))
    }

    func testPermissionIsExplicitAndRequestsContainNoSource() throws {
        let status = Data(#"{"allowed":false,"onceOnly":true}"#.utf8)
        let policy = try JSONDecoder().decode(ReaderImagePolicy.self, from: status)
        XCTAssertFalse(policy.allowed)
        XCTAssertTrue(policy.onceOnly)
        XCTAssertThrowsError(try JSONDecoder().decode(ReaderImagePolicy.self,
                             from: Data(#"{"always":true,"senders":[]}"#.utf8)))
        let load = ReaderImageRequest(accountId: "work", action: "load", messageId: "id", version: "v",
                                      index: 1, once: false)
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(load)) as? [String: Any])
        XCTAssertEqual(Set(json.keys), ["op", "accountId", "action", "messageId", "version", "index", "once"])
        XCTAssertEqual(json["op"] as? String, "readerImages")
        XCTAssertEqual(json["once"] as? Bool, false)
    }
}
