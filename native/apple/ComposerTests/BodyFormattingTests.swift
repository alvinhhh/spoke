#if os(macOS)
import SwiftUI
import XCTest
@testable import Spoke

@MainActor
final class BodyFormattingTests: XCTestCase {
    private func withEditor(_ text: String, _ operation: (MessageTextView, BodyFormatting, () -> ComposeDraft) throws -> Void) throws {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 580, height: 280),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        var draft = ComposeDraft(id: "test", accountId: "work", body: text)
        let editor = DraftEditor(identity: DraftIdentity(draft),
            draft: Binding(get: { draft }, set: { draft = $0 }), autosave: { _ in })
        let handle = BodyEditorHandle()
        var body = BodyEditor(text: text, isEditable: true, leading: 10, trailing: 10,
                              handle: handle, verticalInset: 8, onEdit: { _ in XCTFail("Missing formatting") })
        body.onFormattedEdit = { text, runs, photos in
            editor.apply { $0.applyEditorContent(text, runs: runs, photos: photos) }
        }
        let root = NSHostingView(rootView: body)
        window.contentView = root
        root.layoutSubtreeIfNeeded()
        let view = try XCTUnwrap(handle.formatting.view)
        window.makeFirstResponder(view)
        try operation(view, handle.formatting, { draft })
    }

    func testStylingAnEmojiSelectionSavesEvenWhenWordsStayTheSameThenUndoesAndRedoes() throws {
        try withEditor("👍🏽 Fine") { view, editor, saved in
            let selection = (view.string as NSString).range(of: "Fine")
            view.setSelectedRange(selection)
            editor.toggle(.bold)
            let bold = DraftFormat(start: selection.location, length: 4, style: 1)
            XCTAssertEqual(saved().body, "👍🏽 Fine")
            XCTAssertEqual(saved().formatting, [bold])
            XCTAssertEqual(saved().revision, 1)
            XCTAssertEqual(view.selectedRange(), selection)
            let copy = try JSONDecoder().decode(ComposeDraft.self, from: JSONEncoder().encode(saved()))
            XCTAssertEqual(copy, saved())
            let storage = NSTextStorage(string: copy.body)
            BodyTypography.paint(storage, runs: copy.formatting ?? [], files: [])
            XCTAssertEqual(BodyTypography.runs(storage), [bold])
            let undo = try XCTUnwrap(view.undoManager)
            XCTAssertTrue(undo.canUndo)
            undo.undo()
            XCTAssertNil(saved().formatting)
            XCTAssertEqual(saved().body, "👍🏽 Fine")
            undo.redo()
            XCTAssertEqual(saved().formatting, [bold])
        }
    }

    func testFormattingShortcutsMatchPrintedKeysAndLeaveOtherCommandsAlone() {
        let commands = BodyFormatting.Shortcut.all
        XCTAssertEqual(Set(commands.map(\.keys)).count, commands.count)
        for command in commands {
            let key = String(command.keys.suffix(1)).lowercased()
            let flags: NSEvent.ModifierFlags = command.keys.hasPrefix("⇧") ? [.shift, .command] : .command
            XCTAssertTrue(command.matches(key, flags), command.title)
            XCTAssertFalse(command.matches(key, flags.union(.control)), command.title)
            XCTAssertFalse(command.matches(key, flags.union(.option)), command.title)
            XCTAssertFalse(command.matches(key, flags.subtracting(.command)), command.title)
        }
        for (shifted, printed) in [("%", "5"), ("^", "6"), ("&", "7"), ("*", "8"), ("(", "9"), ("_", "-"), ("=", "+")] {
            let matches = commands.filter { $0.matches(shifted, [.command, .shift]) }
            XCTAssertEqual(matches.map(\.keys), ["⇧⌘" + printed])
            XCTAssertFalse(commands.contains { $0.matches(shifted, .command) })
        }
    }

    func testFontAndSizeShortcutsRetainTheSelectionAndRespectTheLargestSize() throws {
        try withEditor("Map") { view, _, saved in
            view.selectAll(nil)
            let window = try XCTUnwrap(view.window)
            @MainActor func press(_ key: String) throws {
                let event = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero,
                    modifierFlags: [.shift, .command], timestamp: 0, windowNumber: window.windowNumber,
                    context: nil, characters: key, charactersIgnoringModifiers: key, isARepeat: false, keyCode: 0))
                XCTAssertTrue(view.performKeyEquivalent(with: event))
                XCTAssertEqual(view.selectedRange(), NSRange(location: 0, length: 3))
            }
            try press("6")
            XCTAssertEqual(saved().formatting?.first?.font, .arial)
            try press("%")
            XCTAssertNil(saved().formatting)
            try press("+")
            try press("=")
            XCTAssertEqual(saved().formatting?.first?.size, 26)
            let revision = saved().revision
            try press("+")
            XCTAssertEqual(saved().revision, revision)
            try press("-")
            try press("x")
            XCTAssertEqual(saved().formatting, [DraftFormat(start: 0, length: 3, style: 8, size: 18)])
        }
    }

    func testTypingAtAnEmptyCaretAndUsingParagraphTools() throws {
        try withEditor("") { view, editor, saved in
            editor.toggle(.italic)
            view.insertText("Hello", replacementRange: view.selectedRange())
            XCTAssertEqual(saved().formatting, [DraftFormat(start: 0, length: 5, style: 2)])
            editor.toggle(.italic)
            view.insertText("\nNext", replacementRange: view.selectedRange())
            view.setSelectedRange(NSRange(location: 6, length: 4))
            editor.change(paragraph: true) { $0.alignment = .right }
            editor.indent(1)
            editor.toggle(.quote)
            XCTAssertEqual(saved().formatting?.last, DraftFormat(start: 6, length: 4, style: 16, alignment: .right, indent: 1))
            editor.change { $0 = DraftFormat() }
            XCTAssertEqual(saved().formatting, [DraftFormat(start: 0, length: 5, style: 2)])
        }
    }

    func testLinkAppliesOnlyToLabelAndCanBeEditedFromInsideAWord() throws {
        try withEditor("See this") { view, editor, saved in
            view.setSelectedRange(NSRange(location: 4, length: 4))
            editor.startLink()
            let link = try XCTUnwrap(editor.link)
            XCTAssertEqual(link.original, "this")
            XCTAssertTrue(editor.finishLink(link, label: "the map", destination: "example.test/map"))
            view.insertText(".", replacementRange: view.selectedRange())
            XCTAssertEqual(saved().body, "See the map.")
            XCTAssertEqual(saved().formatting, [DraftFormat(start: 4, length: 7, link: "https://example.test/map")])
            view.setSelectedRange(NSRange(location: 7, length: 0))
            editor.startLink()
            let edit = try XCTUnwrap(editor.link)
            XCTAssertEqual(edit.original, "the map")
            XCTAssertTrue(editor.finishLink(edit, label: edit.original, destination: nil))
            XCTAssertNil(saved().formatting)
        }
    }

    func testListsKeepBothLinesAndContinueOnReturn() throws {
        try withEditor("Mon\nTue") { view, editor, saved in
            view.selectAll(nil)
            editor.list(.number)
            XCTAssertEqual(saved().body, "1. Mon\n2. Tue")
            view.setSelectedRange(NSRange(location: view.string.utf16.count, length: 0))
            view.insertNewline(nil)
            XCTAssertEqual(saved().body, "1. Mon\n2. Tue\n3. ")
            view.insertNewline(nil)
            XCTAssertEqual(saved().body, "1. Mon\n2. Tue\n")
            view.selectAll(nil)
            editor.list(.bullet)
            XCTAssertEqual(saved().body, "• Mon\n• Tue\n")
            editor.list(.bullet)
            XCTAssertEqual(saved().body, "Mon\nTue\n")
        }
    }

    func testInsertingANumberedItemRenumbersOnlyTheFollowingSequenceInOneEdit() throws {
        let original = "8. Mon\n9. Tue\n10. Wed\n2027. Report\n\n-- \nSam"
        try withEditor(original) { view, editor, saved in
            view.setSelectedRange((original as NSString).range(of: "Tue"))
            editor.toggle(.bold)
            view.setSelectedRange(NSRange(location: 6, length: 0))
            view.insertNewline(nil)
            XCTAssertEqual(saved().body, "8. Mon\n9. \n10. Tue\n11. Wed\n2027. Report\n\n-- \nSam")
            XCTAssertEqual(view.selectedRange(), NSRange(location: 10, length: 0))
            let range = (saved().body as NSString).range(of: "Tue")
            XCTAssertEqual(saved().formatting?.first(where: { $0.contains(.bold) })?.range, range)
            let undo = try XCTUnwrap(view.undoManager)
            undo.undo()
            XCTAssertEqual(saved().body, original)
            undo.redo()
            view.setSelectedRange(NSRange(location: 10, length: 0))
            view.insertNewline(nil)
            XCTAssertEqual(saved().body, "8. Mon\n\n9. Tue\n10. Wed\n2027. Report\n\n-- \nSam")
        }
    }

    func testSignatureReplacementAndSuggestionCannotExtendLinksIntoNewText() {
        var draft = ComposeDraft(id: "test", accountId: "work", body: "Read here\n\n-- \nSam",
                                 formatting: [DraftFormat(start: 5, length: 4, link: "https://example.test/")])
        draft.body = "Please read here\n\n-- \nSam"
        XCTAssertEqual(draft.formatting?.first?.start, 12)
        draft.body = "Please read here\n\n-- \nJo"
        XCTAssertEqual(draft.formatting?.first?.range, NSRange(location: 12, length: 4))
        draft.body = "Please read tomorrow\n\n-- \nJo"
        XCTAssertNil(draft.formatting)
    }

    func testRewriteBetweenStylesDropsTheWholeLinkButKeepsAnotherWithTheSameTarget() {
        let url = "https://example.test/map"
        var draft = ComposeDraft(id: "test", accountId: "work", body: "😀roadmap + map", formatting: [
            DraftFormat(start: 2, length: 4, style: 1, link: url),
            DraftFormat(start: 6, length: 3, link: url),
            DraftFormat(start: 12, length: 3, link: url)
        ])
        draft.body = "😀road & map + map"
        XCTAssertEqual(draft.formatting, [DraftFormat(start: 2, length: 4, style: 1),
                                          DraftFormat(start: 15, length: 3, link: url)])
    }

    func testRewritingNewlinesAndCombiningMarksKeepsUTF16Boundaries() throws {
        var draft = ComposeDraft(id: "test", accountId: "work", body: "😀cafe\u{301}\r\nmap",
                                 formatting: [DraftFormat(start: 9, length: 3, style: 2)])
        for (text, start) in [("😀cafe\u{301}\nmap", 8), ("😀café\r\nmap", 8), ("😀café\rmap", 7)] {
            draft.body = text
            let style = try XCTUnwrap(draft.formatting?.first)
            XCTAssertEqual(style.start, start)
            XCTAssertEqual((draft.body as NSString).substring(with: style.range), "map")
        }
    }

    func testRemovingAnInlineFileReindexesFollowingPhotosAndKeepsText() {
        var draft = ComposeDraft(id: "test", accountId: "work", body: "x\u{fffc}y\u{fffc}z",
            formatting: [DraftFormat(start: 1, length: 1, image: 0), DraftFormat(start: 3, length: 1, image: 1),
                         DraftFormat(start: 4, length: 1, style: 2)],
            attachments: ["a", "b"].map { ComposeAttachment(name: $0, mime: "image/png", data: "") })
        draft.removeFile(at: 0)
        XCTAssertEqual(draft.body, "xy\u{fffc}z")
        XCTAssertEqual(draft.formatting, [DraftFormat(start: 2, length: 1, image: 0), DraftFormat(start: 3, length: 1, style: 2)])
    }

    private func imageData(_ type: NSBitmapImageRep.FileType) throws -> Data {
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 1, pixelsHigh: 1,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.setColor(.systemBlue, atX: 0, y: 0)
        return try XCTUnwrap(bitmap.representation(using: type, properties: [:]))
    }

    func testPastedScreenshotPrefersPNGAndDoesNotReplacePlainTextOrReadFiles() throws {
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        let png = try imageData(.png)
        board.declareTypes([.tiff, .png], owner: nil)
        XCTAssertTrue(board.setData(try imageData(.tiff), forType: .tiff))
        XCTAssertTrue(board.setData(png, forType: .png))
        try withEditor("A") { view, _, saved in
            XCTAssertFalse(view.readablePasteboardTypes.contains(.png))
            var photos: [Data] = []
            view.onPastePhoto = { photos.append($0) }
            XCTAssertFalse(view.readablePasteboardTypes.contains(.fileURL))
            let type = try XCTUnwrap(board.availableType(from: view.readablePasteboardTypes))
            XCTAssertEqual(type, .png)
            XCTAssertTrue(view.readSelection(from: board, type: type))
            XCTAssertEqual(photos, [png])
            XCTAssertEqual(saved().body, "A")
            view.isEditable = false
            XCTAssertFalse(view.readSelection(from: board, type: type))
            XCTAssertEqual(photos.count, 1)
        }
    }

    func testClipboardKeepsPNGAndConvertsTIFFToAnEmbeddedPictureWithinTheBudget() async throws {
        let png = try imageData(.png)
        let untouched = try await AttachmentLoader.clipboardPicture(png, remaining: png.count, limit: png.count)
        XCTAssertEqual(untouched.data, png.base64EncodedString())
        let tiff = try imageData(.tiff)
        let converted = try await AttachmentLoader.clipboardPicture(tiff, remaining: 20_000, limit: 20_000)
        XCTAssertEqual(converted.mime, "image/png")
        XCTAssertEqual(converted.name, "Image.png")
        XCTAssertNotNil(BodyTypography.preview(converted))
        do {
            _ = try await AttachmentLoader.clipboardPicture(tiff, remaining: 1, limit: 100)
            XCTFail("A converted photo has to fit with the other attachments")
        } catch let error as AttachmentError {
            XCTAssertEqual(error, .tooLarge(name: "Image.png", limit: 100))
        }
        do {
            _ = try await AttachmentLoader.clipboardPicture(Data("No image".utf8), remaining: 100, limit: 100)
            XCTFail("Text cannot be pasted as a picture")
        } catch let error as AttachmentError {
            XCTAssertEqual(error, .unreadable(name: "Pasted image"))
        }
    }

    func testPhotoInsertionAndRemovalUndoWithTheFile() throws {
        let png = try imageData(.png)
        let file = ComposeAttachment(name: "spot.png", mime: "image/png", data: png.base64EncodedString())
        try withEditor("AB") { view, editor, saved in
            let preview = try XCTUnwrap(BodyTypography.preview(file))
            view.setSelectedRange(NSRange(location: 1, length: 0))
            XCTAssertTrue(editor.insertPicture(index: 0, preview: preview))
            XCTAssertEqual(saved().body, "A\u{fffc}B")
            XCTAssertEqual(saved().attachments, [file])
            let undo = try XCTUnwrap(view.undoManager)
            undo.undo()
            XCTAssertEqual(saved().body, "AB")
            XCTAssertTrue(saved().attachments.isEmpty)
            undo.redo()
            XCTAssertEqual(saved().attachments, [file])
            XCTAssertEqual(saved().formatting, [DraftFormat(start: 1, length: 1, image: 0)])
            view.setSelectedRange(NSRange(location: 2, length: 0))
            view.deleteBackward(nil)
            XCTAssertEqual(saved().body, "AB")
            XCTAssertTrue(saved().attachments.isEmpty)
            XCTAssertNil(saved().formatting)
            undo.undo()
            XCTAssertEqual(saved().body, "A\u{fffc}B")
            XCTAssertEqual(saved().attachments, [file])
        }
    }

    func testRestoringTwoUsesOfTheSamePictureKeepsOneFileEvenIfItsPreviewIsUnavailable() {
        let file = ComposeAttachment(name: "map.png", mime: "image/png", data: "QQ==")
        let storage = NSTextStorage(string: "\u{fffc} or \u{fffc}")
        let runs = [DraftFormat(start: 0, length: 1, image: 0), DraftFormat(start: 5, length: 1, image: 0)]
        BodyTypography.paint(storage, runs: runs, files: [file])
        var draft = ComposeDraft(id: "test", accountId: "work")
        draft.applyEditorContent(storage.string, runs: BodyTypography.runs(storage),
                                 photos: BodyTypography.photos(storage, runs: runs))
        XCTAssertEqual(draft.attachments, [file])
        XCTAssertEqual(draft.formatting, runs)
        draft.editPlainText("or \u{fffc}")
        XCTAssertEqual(draft.attachments, [file])
        draft.editPlainText("or ")
        XCTAssertTrue(draft.attachments.isEmpty)
    }

    func testRestoredPhotoCannotReplaceAFileThatReusedItsSlot() {
        let pdf = ComposeAttachment(name: "document.pdf", mime: "application/pdf", data: "YQ==")
        let photo = ComposeAttachment(name: "spot.png", mime: "image/png", data: "Yg==")
        var draft = ComposeDraft(id: "photo", accountId: "work", attachments: [pdf])
        draft.applyEditorContent("\u{fffc}", runs: [DraftFormat(start: 0, length: 1, image: 0)], photos: [0: photo])
        XCTAssertEqual(draft.attachments, [pdf, photo])
        XCTAssertEqual(draft.formatting?.first?.image, 1)
        draft.editPlainText("")
        XCTAssertEqual(draft.attachments, [pdf])
        XCTAssertNil(draft.formatting)
    }

    func testOnlyWebAndSingleEmailTargetsAreAllowed() {
        XCTAssertEqual(DraftFormat.destination("HTTPS://example.test/"), "https://example.test/")
        XCTAssertEqual(DraftFormat.destination("lee@example.test"), "mailto:lee@example.test")
        for value in ["file:///tmp/report.txt", "javascript:alert(1)", "x\ny", "https://user:pw@example.test", "mailto:a@example.test?subject=hi"] {
            XCTAssertNil(DraftFormat.destination(value), value)
        }
    }

    func testPastingFormattedTextKeepsSafeStylesAndCanMatchTheDestination() throws {
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        let content = NSMutableAttributedString(string: "The map")
        content.addAttributes([.font: NSFont.boldSystemFont(ofSize: 18), .link: "https://example.test/map"],
                              range: NSRange(location: 4, length: 3))
        content.addAttribute(.link, value: "file:///tmp/no.txt", range: NSRange(location: 0, length: 3))
        let data = try XCTUnwrap(content.rtf(from: NSRange(location: 0, length: 7), documentAttributes: [:]))
        board.declareTypes([.string, .rtf], owner: nil)
        XCTAssertTrue(board.setString(content.string, forType: .string))
        XCTAssertTrue(board.setData(data, forType: .rtf))
        try withEditor("") { view, _, saved in
            XCTAssertTrue(view.readSelection(from: board, type: .rtf))
            XCTAssertEqual(saved().body, "The map")
            let runs = try XCTUnwrap(saved().formatting)
            XCTAssertEqual(runs.compactMap(\.link), ["https://example.test/map"])
            XCTAssertTrue(runs.last?.contains(.bold) == true)
            XCTAssertEqual(runs.last?.size, 18)
            view.selectAll(nil)
            view.typingAttributes = BodyTypography.attributes(DraftFormat())
            XCTAssertTrue(view.readSelection(from: board, type: .string))
            XCTAssertEqual(saved().body, "The map")
            XCTAssertNil(saved().formatting)
            XCTAssertFalse(view.readSelection(from: board, type: .html))
            XCTAssertFalse(view.readablePasteboardTypes.contains(.rtfd))
        }
    }

    func testCopyWithinDraftKeepsTheExactStylesAndAnotherEditorReceivesALink() throws {
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        try withEditor("Read") { view, editor, saved in
            view.selectAll(nil)
            editor.change { $0.link = "https://example.test/read"; $0.font = .georgia; $0.color = 0x2244aa }
            let original = try XCTUnwrap(saved().formatting?.first)
            let types = view.writablePasteboardTypes
            board.declareTypes(types, owner: nil)
            for type in types { XCTAssertTrue(view.writeSelection(to: board, type: type)) }
            XCTAssertEqual(board.string(forType: .string), "Read")
            view.setSelectedRange(NSRange(location: 4, length: 0))
            XCTAssertTrue(view.readSelection(from: board, type: try XCTUnwrap(types.first)))
            XCTAssertEqual(saved().body, "ReadRead")
            XCTAssertEqual(saved().formatting, [original.at(NSRange(location: 0, length: 8))])
        }
        try withEditor("") { view, _, saved in
            XCTAssertTrue(view.readSelection(from: board, type: try XCTUnwrap(view.readablePasteboardTypes.first)))
            XCTAssertEqual(saved().body, "Read")
            XCTAssertEqual(saved().formatting?.first?.link, "https://example.test/read")
        }
    }

    func testPlainPasteReplacesALinkAndEmbeddedObjectsFallBackToText() throws {
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        board.declareTypes([.string, .rtf], owner: nil)
        XCTAssertTrue(board.setString("updated", forType: .string))
        XCTAssertTrue(board.setData(Data(#"{\rtf1 A{\pict\pngblip 00}B}"#.utf8), forType: .rtf))
        try withEditor("old") { view, editor, saved in
            view.selectAll(nil)
            editor.change { $0.link = "https://example.test/old" }
            view.selectAll(nil)
            view.typingAttributes = BodyTypography.attributes(DraftFormat(style: 1, link: "https://example.test/old"))
            XCTAssertTrue(view.readSelection(from: board, type: .rtf))
            XCTAssertEqual(saved().body, "updated")
            XCTAssertEqual(saved().formatting, [DraftFormat(start: 0, length: 7, style: 1)])
            XCTAssertTrue(saved().attachments.isEmpty)
        }
    }
}
#endif
