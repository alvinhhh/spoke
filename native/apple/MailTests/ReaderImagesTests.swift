import AppKit
import XCTest
@testable import Spoke

final class ReaderImagesTests: XCTestCase {
    func testFormattingExceptionsAreIndependentOfRemoteImageSites() throws {
        let status = Data(#"{"always":false,"formatted":false,"senders":[],"formattedSenders":["news@example.org"]}"#.utf8)
        let settings = try JSONDecoder().decode(ReaderImageSettings.self, from: status)
        XCTAssertFalse(settings.always)
        XCTAssertEqual(settings.formatted, false)
        XCTAssertEqual(settings.formattedSenders, ["news@example.org"])
        XCTAssertTrue(settings.senders.isEmpty)
        let request = ReaderImageRequest(accountId: "home", action: "setFormattedSender",
                                         sender: "news@example.org", allowed: true)
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(request)) as? [String: Any])
        XCTAssertEqual(Set(json.keys), ["op", "accountId", "action", "sender", "allowed"])
        XCTAssertEqual(json["allowed"] as? Bool, true)
        let old = try JSONDecoder().decode(ReaderImageSettings.self, from: Data(#"{"always":false,"senders":[]}"#.utf8))
        XCTAssertFalse(old.always)
        XCTAssertNil(old.formattedSenders)
    }

    func testOnlyTheDownloadedReceiptCanInheritImageLoading() throws {
        let owner = MailAccount(id: "work", provider: .graph, email: "me@example.org", name: "Work",
                                aliases: [], signature: "", sample: false)
        func letter(_ id: String = "receipt", _ account: String = "work", _ thread: String = "order",
                    version: String = "new") -> MailMessage {
            MailMessage(id: id, accountId: account, threadId: thread, internetId: "", inReplyTo: "", references: [],
                        from: "shop@example.com", senderName: "Shop", subject: "Receipt", body: "Total", revision: "1",
                        to: [], cc: [], at: 1, attachments: [], labels: [], unread: false, starred: false,
                        pictures: PictureLayout(version: version, sender: nil, items: [.init(offset: 0, alt: "Shop", remote: true)]),
                        folder: "inbox")
        }
        var old = letter(version: "old")
        old.canRequestHtml = true
        let manual = try XCTUnwrap(MessageLoad(old, account: owner))
        XCTAssertTrue(manual.refreshFormatting)
        XCTAssertFalse(manual.automaticFormatting)
        old.formatSender = "shop@example.com"
        XCTAssertNil(MessageLoad(old, account: owner))
        old.formatSender = nil
        old.canRequestHtml = nil
        old.needsHtmlRefresh = true
        let target = try XCTUnwrap(MessageLoad(old, account: owner))
        XCTAssertTrue(target.automaticFormatting)
        let result = try JSONDecoder().decode(ProviderResult.self,
            from: Data(#"{"changed":1,"more":false,"readerImageVersion":"new"}"#.utf8))
        XCTAssertTrue(target.loadedImageVersion(result, in: letter()))
        for other in [old, letter("newer"), letter("receipt", "home"), letter("receipt", "work", "other")] {
            XCTAssertFalse(target.loadedImageVersion(result, in: other))
        }
        XCTAssertFalse(target.loadedImageVersion(.init(more: false, changed: 0, incomplete: nil,
                                                        readerImageVersion: "new"), in: letter()))
        XCTAssertNil(target.formattingIssue)
        for issue in ["notFound", "tooLarge", "unavailable"] {
            old.htmlRefreshIssue = issue
            let retry = try XCTUnwrap(MessageLoad(old, account: owner))
            XCTAssertNotNil(retry.formattingIssue)
            XCTAssertTrue(retry.refreshFormatting)
        }
    }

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
        let ticket = try XCTUnwrap(ReaderPicture.decode(try raster(width: 540, height: 2700), maxPixels: 6_000_000))
        XCTAssertEqual(ticket.width, 540)
        XCTAssertEqual(ticket.height, 2700)
        let thumbnail = try XCTUnwrap(ReaderPicture.decode(try raster(width: 540, height: 2700), maxPixels: 300_000))
        XCTAssertLessThanOrEqual(thumbnail.width * thumbnail.height, 300_000)
        XCTAssertGreaterThan(thumbnail.width, 200)
    }

    @MainActor
    func testSlowImageDoesNotBlockTheRestOfAReceiptOrExceedItsPixelBudget() async throws {
        let bytes = try raster(width: 256, height: 256)
        let (waiting, release) = AsyncStream<Void>.makeStream()
        let deadline = Task {
            try await Task.sleep(for: .seconds(12))
            release.finish()
        }
        defer { deadline.cancel(); release.finish() }
        var shown: [Int] = []
        var decoded = 0
        let limited = await ReaderPictureBatch.load(Array(0..<6), pixels: 60_000, isCurrent: { true }, fetch: { index in
            if index == 0 { for await _ in waiting {} }
            return bytes
        }) { index, result in
            guard case .ready(let image) = result else { return XCTFail("Expected the picture to decode") }
            shown.append(index)
            decoded += image.width * image.height
            if index == 3 { release.finish() }
        }
        XCTAssertFalse(limited)
        XCTAssertEqual(shown.sorted(), Array(0..<6))
        XCTAssertLessThan(try XCTUnwrap(shown.firstIndex(of: 3)), try XCTUnwrap(shown.firstIndex(of: 0)))
        XCTAssertLessThanOrEqual(decoded, 60_000)
    }

    @MainActor
    func testNewsletterIconsDoNotShrinkItsFirstPhoto() async throws {
        let photo = try raster(width: 1200, height: 600)
        let icon = try raster(width: 32, height: 32)
        var decoded = 0
        var widths = [Int: Int]()
        let limited = await ReaderPictureBatch.load(Array(0..<40), pixels: 6_000_000, isCurrent: { true }, fetch: { index in
            index == 1 ? photo : icon
        }) { index, result in
            guard case .ready(let image) = result else { return XCTFail("Expected a readable image") }
            widths[index] = image.width
            decoded += image.width * image.height
        }
        XCTAssertFalse(limited)
        XCTAssertEqual(widths.count, 40)
        XCTAssertEqual(widths[1], 1200)
        XCTAssertLessThanOrEqual(decoded, 6_000_000)
    }

    @MainActor
    func testLeavingAReceiptStopsQueuedPicturesAndDropsLateResults() async throws {
        actor Requests {
            var indices = Set<Int>()
            func add(_ index: Int) { indices.insert(index) }
        }
        let requests = Requests()
        let bytes = try raster(width: 32, height: 16)
        var shown: [Int] = []
        let limited = await ReaderPictureBatch.load(Array(0..<16), pixels: 1_000_000,
                                                     isCurrent: { shown.isEmpty }, fetch: { index in
            await requests.add(index)
            return bytes
        }) { index, _ in shown.append(index) }
        let started = await requests.indices
        XCTAssertFalse(limited)
        XCTAssertEqual(shown.count, 1)
        XCTAssertTrue(started.isSubset(of: [0, 1, 2]))
        XCTAssertTrue(started.contains(try XCTUnwrap(shown.first)))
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
