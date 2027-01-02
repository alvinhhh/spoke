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
        XCTAssertTrue(manual.loadForSender)
        old.formatSender = "shop@example.com"
        XCTAssertNil(MessageLoad(old, account: owner))
        old.formatSender = nil
        old.canRequestHtml = nil
        old.needsHtmlRefresh = true
        let target = try XCTUnwrap(MessageLoad(old, account: owner))
        XCTAssertTrue(target.automaticFormatting)
        var partial = old
        partial.readerHtml = "<h2>Order 41</h2>"
        XCTAssertNil(MessageLoad(partial, account: owner))
        partial.canRequestHtml = true
        XCTAssertTrue(try XCTUnwrap(MessageLoad(partial, account: owner)).automaticFormatting)
        XCTAssertTrue(try XCTUnwrap(MessageLoad(partial, account: owner)).loadForSender)
        partial.needsHtmlRefresh = nil
        XCTAssertNil(MessageLoad(partial, account: owner))
        partial.needsHtmlRefresh = false
        for version in [0, 1, 2, 3, 4, 99] {
            partial.htmlVersion = version
            let decoded = try JSONDecoder().decode(MailMessage.self, from: JSONEncoder().encode(partial))
            let request = MessageLoad(decoded, account: owner)
            if (1...3).contains(version) {
                let action = try XCTUnwrap(request)
                XCTAssertTrue(action.hasSavedLayout && action.refreshFormatting)
                XCTAssertTrue(action.manualLayoutRefresh)
                XCTAssertFalse(action.automaticFormatting)
                XCTAssertFalse(action.loadForSender)
                var blocked = decoded
                blocked.canRequestHtml = false
                XCTAssertNil(MessageLoad(blocked, account: owner))
            } else {
                XCTAssertNil(request)
            }
        }
        partial.htmlVersion = 1
        partial.canRequestHtml = nil
        XCTAssertNil(MessageLoad(partial, account: owner))
        let result = try JSONDecoder().decode(ProviderResult.self,
            from: Data(#"{"changed":1,"more":false,"readerImageVersion":"new"}"#.utf8))
        let receipt = try XCTUnwrap(target.pictureReceipt(result))
        XCTAssertTrue(receipt.matches(letter()))
        for other in [old, letter("newer"), letter("receipt", "home"), letter("receipt", "work", "other")] {
            XCTAssertFalse(receipt.matches(other))
        }
        XCTAssertNil(target.pictureReceipt(.init(more: false, changed: 0, incomplete: nil, readerImageVersion: "new")))
        XCTAssertNil(target.pictureReceipt(.init(more: false, changed: 1, incomplete: nil, readerImageVersion: "")))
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

    func testOnlyTransparentArtworkWithConsistentInkGetsABackdrop() throws {
        func ticket(_ left: CGFloat, _ right: CGFloat, alpha: CGFloat = 1, full: Bool = false) throws -> CGImage {
            let context = try XCTUnwrap(CGContext(data: nil, width: 320, height: 96, bitsPerComponent: 8,
                bytesPerRow: 4 * 320, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
            for (x, tone) in [(0, left), (160, right)] {
                context.setFillColor(red: tone, green: tone, blue: tone, alpha: alpha)
                context.fill(CGRect(x: x, y: 0, width: 160, height: full ? 96 : 48))
            }
            return try XCTUnwrap(context.makeImage())
        }
        XCTAssertNil(PictureBackdrop(try ticket(0, 0, alpha: 0)))
        XCTAssertNil(PictureBackdrop(try ticket(0, 0, full: true)))
        XCTAssertNil(PictureBackdrop(try ticket(1, 0)))
        XCTAssertNil(PictureBackdrop(try ticket(0.5, 0.5)))
        XCTAssertEqual(PictureBackdrop(try ticket(0, 0.5)), .light)
        XCTAssertEqual(PictureBackdrop(try ticket(1, 0.5)), .dark)
        XCTAssertEqual(PictureBackdrop(try ticket(1, 1, alpha: 0.3)), .dark)
        XCTAssertEqual(PictureBackdrop(try ticket(0.1, 0.2)), .light)
    }

    func testRoundPhotosKeepTransparentCorners() throws {
        for tone in [CGFloat(0.05), CGFloat(0.95)] {
            let context = try XCTUnwrap(CGContext(data: nil, width: 128, height: 128, bitsPerComponent: 8,
                bytesPerRow: 4 * 128, space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
            context.setFillColor(red: tone, green: tone, blue: tone, alpha: 1)
            context.fillEllipse(in: CGRect(x: 0, y: 0, width: 128, height: 128))
            XCTAssertNil(PictureBackdrop(try XCTUnwrap(context.makeImage())))
        }
    }

    @MainActor
    func testPlainTextBackdropResolvesWithAppearanceAndOnlyCoversTheAttachment() throws {
        let image = try XCTUnwrap(ReaderPicture.decode(try raster(width: 72, height: 48), maxPixels: 4096))
        let text = NSMutableAttributedString(string: "AB")
        let picture = ReaderPicture(index: 0, item: .init(offset: 1, alt: "Ticket", remote: false),
                                    bitmap: image, backdrop: .light)
        ReaderPicture.insert([picture], into: text, width: 320)
        let slot = (text.string as NSString).range(of: "\u{fffc}")
        guard slot.location != NSNotFound else { return XCTFail("Missing inline picture") }
        var range = NSRange()
        let color = try XCTUnwrap(text.attribute(.backgroundColor, at: slot.location, effectiveRange: &range) as? NSColor)
        XCTAssertEqual(range, slot)
        for (name, visible) in [(NSAppearance.Name.aqua, false), (.darkAqua, true)] {
            let appearance = try XCTUnwrap(NSAppearance(named: name))
            appearance.performAsCurrentDrawingAppearance {
                XCTAssertEqual(color.alphaComponent > 0, visible)
            }
        }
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
            guard case .ready(let image, _) = result else { return XCTFail("Expected the picture to decode") }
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
            guard case .ready(let image, _) = result else { return XCTFail("Expected a readable image") }
            widths[index] = image.width
            decoded += image.width * image.height
        }
        XCTAssertFalse(limited)
        XCTAssertEqual(widths.count, 40)
        XCTAssertEqual(widths[1], 1200)
        XCTAssertLessThanOrEqual(decoded, 6_000_000)
    }

    @MainActor
    func testLargeNewsletterKeepsMultiplePhotosClearBeforeSmallOrBlockedPictures() async throws {
        let photo = try raster(width: 1200, height: 1000)
        let banner = try raster(width: 1200, height: 600)
        let icon = try raster(width: 32, height: 32)
        for allowRemote in [false, true] {
            let items = (0..<64).map { PictureLayout.Item(offset: $0, alt: "", remote: $0 >= 3) }
            let layout = PictureLayout(version: "catalog", sender: nil, items: items)
            let indices = allowRemote ? Array(items.indices) : [0, 1, 2]
            var widths: [Int: Int] = [:]
            var used = 0
            let limited = await ReaderPictureBatch.load(indices, layout: layout, pixels: 6_000_000,
                                                         isCurrent: { true }, fetch: { index in
                if !allowRemote { return photo }
                return index < 4 ? banner : icon
            }) { index, result in
                guard case .ready(let bitmap, _) = result else { return XCTFail("Expected a picture") }
                widths[index] = bitmap.width
                used += bitmap.width * bitmap.height
            }
            XCTAssertFalse(limited)
            XCTAssertEqual(widths.keys.sorted(), indices)
            for index in 0..<(allowRemote ? 4 : 3) {
                XCTAssertGreaterThanOrEqual(widths[index] ?? 0, allowRemote ? 1000 : 900)
            }
            XCTAssertLessThanOrEqual(used, 6_000_000)
        }
    }

    func testWideBannerReservesOnlyItsDisplaySizeWhileOtherPhotosAreDecoding() throws {
        let frame = try XCTUnwrap(ReaderPicture.Frame(try raster(width: 2400, height: 400)))
        XCTAssertLessThanOrEqual(frame.pixels, 1280 * 214)
        XCTAssertEqual(frame.decode(maxPixels: frame.pixels)?.width, 1280)
    }

    @MainActor
    func testLaterNewsletterPhotosDoNotLoseTheirDetailToTrailingIcons() async throws {
        let icon = try raster(width: 32, height: 32)
        for (height, count) in [(600, 30), (800, 40)] {
            let photo = try raster(width: 1200, height: height)
            let (ready, start) = AsyncStream<Void>.makeStream()
            let photos = Task { for await _ in ready {} }
            let deadline = Task {
                try await Task.sleep(for: .seconds(10))
                start.finish()
            }
            defer { deadline.cancel(); start.finish() }
            var widths = [Int]()
            var used = 0
            let limited = await ReaderPictureBatch.load(Array(0..<count), pixels: 6_000_000,
                                                         isCurrent: { true }, fetch: { index in
                if index < 6 { return photo }
                await photos.value
                return icon
            }) { index, result in
                if index < 6, widths.count == 5 { start.finish() }
                guard case .ready(let bitmap, _) = result else { return XCTFail("Expected a picture") }
                if index < 6 { widths.append(bitmap.width) }
                used += bitmap.width * bitmap.height
            }
            XCTAssertFalse(limited)
            XCTAssertEqual(widths.count, 6)
            XCTAssertGreaterThanOrEqual(widths.min() ?? 0, 750)
            XCTAssertLessThanOrEqual(used, 6_000_000)
        }
    }

    @MainActor
    func testLargePhotosKeepDetailAcrossAnEntireAlbum() async throws {
        let photo = try raster(width: 1280, height: 960)
        var widths: [Int] = []
        var used = 0
        let limited = await ReaderPictureBatch.load(Array(0..<8), pixels: 6_000_000, isCurrent: { true },
                                                      fetch: { _ in photo }) { _, result in
            guard case .ready(let image, _) = result else { return XCTFail("Expected a photo") }
            widths.append(image.width)
            used += image.width * image.height
        }
        XCTAssertFalse(limited)
        XCTAssertEqual(widths.count, 8)
        XCTAssertGreaterThanOrEqual(widths.min() ?? 0, 900)
        XCTAssertLessThanOrEqual(used, 6_000_000)
    }

    @MainActor
    func testRepeatedArtworkUsesOnlyRequestedPositionsAndChargesEachCopy() async throws {
        let layout = try JSONDecoder().decode(PictureLayout.self, from: Data(#"""
        {"version":"order","items":[
            {"offset":0,"alt":"Hidden","remote":true},
            {"offset":5,"alt":"Photo","remote":true},
            {"offset":8,"alt":"Red","remote":true,"sameAs":0},
            {"offset":9,"alt":"Blue","remote":true,"sameAs":0}]}
        """#.utf8))
        actor Requests {
            var indices: [Int] = []
            func add(_ index: Int) { indices.append(index) }
        }
        let requests = Requests()
        let bytes = try raster(width: 300, height: 300)
        var pictures: [Int: CGImage] = [:]
        let limited = await ReaderPictureBatch.load([2, 3, 1], layout: layout, pixels: 60_000,
                                                     isCurrent: { true }, fetch: { index in
            await requests.add(index)
            return bytes
        }) { index, outcome in
            guard case .ready(let bitmap, _) = outcome else { return XCTFail("Expected artwork") }
            pictures[index] = bitmap
        }
        let calls = await requests.indices
        XCTAssertFalse(limited)
        XCTAssertEqual(calls.sorted(), [1, 2])
        XCTAssertEqual(pictures.keys.sorted(), [1, 2, 3])
        XCTAssertTrue(pictures[2] === pictures[3])
        XCTAssertLessThanOrEqual(pictures.values.reduce(0) { $0 + $1.width * $1.height }, 60_000)
    }

    func testOnlyDirectBackwardRemoteReferencesShareArtwork() {
        let items: [PictureLayout.Item] = [
            .init(offset: 0, alt: "", remote: true),
            .init(offset: 1, alt: "", remote: true, sameAs: 0),
            .init(offset: 2, alt: "", remote: true, sameAs: 1),
            .init(offset: 3, alt: "", remote: false, sameAs: 0),
            .init(offset: 4, alt: "", remote: false),
            .init(offset: 5, alt: "", remote: true, sameAs: 4),
            .init(offset: 6, alt: "", remote: true, sameAs: -1),
            .init(offset: 7, alt: "", remote: true, sameAs: 8),
            .init(offset: 8, alt: "", remote: true)
        ]
        let layout = PictureLayout(version: "order", sender: nil, items: items)
        XCTAssertEqual(ReaderPictureBatch.batches(for: Array(items.indices), in: layout),
                       [[0, 1], [2], [3], [4], [5], [6], [7], [8]])
    }

    @MainActor
    func testRepeatedArtworkLeavesRoomForEveryPhotoThatFollows() async throws {
        let photo = try raster(width: 1280, height: 960)
        let items = (0..<13).map {
            PictureLayout.Item(offset: $0, alt: "", remote: true, sameAs: (1..<5).contains($0) ? 0 : nil)
        }
        let layout = PictureLayout(version: "album", sender: nil, items: items)
        var widths = [Int: Int]()
        var used = 0
        let (ready, start) = AsyncStream<Void>.makeStream()
        let firstPicture = Task { for await _ in ready {} }
        defer { start.finish() }
        let limited = await ReaderPictureBatch.load(Array(items.indices), layout: layout,
                                                     pixels: 6_000_000, isCurrent: { true }, fetch: { index in
            if index != 0 { await firstPicture.value }
            return photo
        }) { index, result in
            if index == 0 { start.finish() }
            guard case .ready(let bitmap, _) = result else { return XCTFail("Expected a picture") }
            widths[index] = bitmap.width
            used += bitmap.width * bitmap.height
        }
        XCTAssertFalse(limited)
        XCTAssertEqual(widths.count, items.count)
        XCTAssertGreaterThanOrEqual(widths.values.min() ?? 0, 600)
        XCTAssertLessThanOrEqual(used, 6_000_000)
    }

    @MainActor
    func testOpeningRemoteImagesAfterEmbeddedPhotosKeepsRoomForTheLogo() async throws {
        let photo = try raster(width: 1200, height: 1000)
        let logo = try raster(width: 32, height: 32)
        let items = (0..<6).map { PictureLayout.Item(offset: $0, alt: "", remote: $0 == 5) }
        let layout = PictureLayout(version: "invoice", sender: nil, items: items)
        var used = 0
        var widths = [Int: Int]()
        for indices in [Array(0..<5), [5]] {
            let limited = await ReaderPictureBatch.load(indices, layout: layout, finished: widths.count,
                                                         pixels: 6_000_000 - used, isCurrent: { true },
                                                         fetch: { $0 == 5 ? logo : photo }) { index, result in
                guard case .ready(let bitmap, _) = result else { return XCTFail("Expected a picture") }
                widths[index] = bitmap.width
                used += bitmap.width * bitmap.height
            }
            XCTAssertFalse(limited)
            XCTAssertEqual(widths[5], indices == [5] ? 32 : nil)
        }
        XCTAssertEqual(widths.count, items.count)
        XCTAssertLessThanOrEqual(used, 6_000_000)
    }

    @MainActor
    func testFailedDownloadCanBeRetriedAfterTheOtherPhotosFillThePage() async throws {
        let photo = try raster(width: 1200, height: 1000)
        let (ready, start) = AsyncStream<Void>.makeStream()
        let failure = Task { for await _ in ready {} }
        defer { start.finish() }
        var used = 0
        var loaded = Set<Int>()
        let limited = await ReaderPictureBatch.load(Array(0..<6), pixels: 6_000_000, isCurrent: { true }, fetch: { index in
            if index == 0 { throw URLError(.timedOut) }
            await failure.value
            return photo
        }) { index, result in
            if index == 0 { start.finish() }
            if case .ready(let bitmap, _) = result {
                loaded.insert(index)
                used += bitmap.width * bitmap.height
            }
        }
        XCTAssertFalse(limited)
        XCTAssertEqual(loaded, Set(1..<6))
        let retryLimited = await ReaderPictureBatch.load([0], pixels: 6_000_000 - used, isCurrent: { true },
                                                         fetch: { _ in photo }) { index, result in
            if case .ready(let bitmap, _) = result {
                loaded.insert(index)
                used += bitmap.width * bitmap.height
            }
        }
        XCTAssertFalse(retryLimited)
        XCTAssertEqual(loaded, Set(0..<6))
        XCTAssertLessThanOrEqual(used, 6_000_000)
    }

    @MainActor
    func testRepeatedPicturesKeepTheirSizeWhenOtherArtworkFits() async throws {
        for (copies, tileWidth, tileHeight) in [(12, 600, 400), (55, 32, 32)] {
            let tile = try raster(width: tileWidth, height: tileHeight)
            let icon = try raster(width: 32, height: 32)
            let photo = try raster(width: 1200, height: 600)
            let items = (0..<(copies + 8)).map {
                PictureLayout.Item(offset: $0, alt: "", remote: true, sameAs: (1..<copies).contains($0) ? 0 : nil)
            }
            let layout = PictureLayout(version: "catalog", sender: nil, items: items)
            var widths = [Int: Int]()
            var used = 0
            let limited = await ReaderPictureBatch.load(Array(items.indices), layout: layout,
                                                         pixels: 6_000_000, isCurrent: { true }, fetch: { index in
                if index == 0 { return tile }
                if index == copies { return photo }
                return icon
            }) { index, result in
                guard case .ready(let bitmap, _) = result else { return XCTFail("Expected a readable picture") }
                widths[index] = bitmap.width
                used += bitmap.width * bitmap.height
            }
            XCTAssertFalse(limited)
            XCTAssertEqual(widths.count, items.count)
            XCTAssertEqual(Set((0..<copies).compactMap { widths[$0] }), [tileWidth])
            XCTAssertEqual(widths[copies], 1200)
            XCTAssertLessThanOrEqual(used, 6_000_000)
        }
    }

    @MainActor
    func testLeavingDuringDisplayStopsAllRemainingCopies() async throws {
        let items = (0..<4).map {
            PictureLayout.Item(offset: $0, alt: "", remote: true, sameAs: $0 == 0 ? nil : 0)
        }
        let layout = PictureLayout(version: "order", sender: nil, items: items)
        let bytes = try raster(width: 100, height: 60)
        var shown: [Int] = []
        _ = await ReaderPictureBatch.load([0, 1, 2, 3], layout: layout, pixels: 60_000,
                                          isCurrent: { shown.isEmpty }, fetch: { _ in bytes }) { index, _ in
            shown.append(index)
        }
        XCTAssertEqual(shown, [0])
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
            ReaderPicture(index: index, item: .init(offset: offset, alt: "Box", remote: false), bitmap: bitmap, backdrop: nil)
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
