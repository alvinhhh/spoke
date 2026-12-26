import XCTest
@testable import Spoke

final class BodyEditorSignatureTests: XCTestCase {
    private let signature = "-- \nBest,\nAlex Chen\nNorthwind Studio"

    private func marked(_ body: String) -> String? {
        BodySignature.range(in: body).map { (body as NSString).substring(with: $0) }
    }

    func testMarksFromTheSeparatorToTheEnd() {
        XCTAssertEqual(marked("Hello Maya,\n\n" + signature), signature)
        XCTAssertEqual(marked("\n\n" + signature), signature)
        XCTAssertEqual(marked("Mine.\n\n--\nAlex"), "--\nAlex")
    }

    func testCountsInUTF16() {
        let message = "Thanks 👩‍👩‍👧 é 你好\n\n"
        XCTAssertEqual(BodySignature.range(in: message + signature)?.location, message.utf16.count)
        XCTAssertEqual(marked(message + signature), signature)
    }

    func testStopsAtQuotedText() {
        let quote = "\n\nOn 3 June, maya@paper.example wrote:\n> The new quote is USD 650."
        XCTAssertEqual(marked("Mine.\n\n" + signature + quote), signature)
    }

    func testLeavesOtherTextAlone() {
        for body in ["", "\n\n", "Mine.", "Costs -- as agreed -- are fine.", "Best,\nAlex Chen"] {
            XCTAssertNil(BodySignature.range(in: body), body)
        }
    }

    func testSkipsVeryLongBodies() {
        let tail = "\n\n" + signature
        let room = BodySignature.longestParsedBody - tail.utf16.count
        XCTAssertEqual(marked(String(repeating: "a", count: room) + tail), signature)
        XCTAssertNil(marked(String(repeating: "a", count: room + 1) + tail))
    }

    #if os(iOS)
    @MainActor
    private func editor(_ body: String, handle: BodyEditorHandle? = nil) -> (UITextView, BodyEditor.Coordinator) {
        let coordinator = BodyEditor.Coordinator(handle: handle ?? BodyEditorHandle(), onEdit: { _ in })
        let view = UITextView(frame: CGRect(x: 0, y: 0, width: 320, height: 480))
        view.font = .preferredFont(forTextStyle: .body)
        view.delegate = coordinator
        coordinator.apply(body, to: view)
        return (view, coordinator)
    }

    @MainActor
    private func colored(_ view: UITextView) -> [String] {
        var found: [String] = []
        let storage = view.textStorage
        storage.enumerateAttribute(.foregroundColor, in: NSRange(location: 0, length: storage.length)) { value, range, _ in
            if value as? UIColor == BodySignature.color {
                found.append((storage.string as NSString).substring(with: range))
            }
        }
        return found
    }

    @MainActor
    func testColorsOnlyTheSignatureAndKeepsTextFontAndCaret() {
        let body = "Hello Maya,\n\n" + signature
        let (view, coordinator) = editor(body)
        XCTAssertEqual(colored(view), [signature])

        view.selectedRange = NSRange(location: 3, length: 4)
        coordinator.markSignature(in: view)
        XCTAssertEqual(view.selectedRange, NSRange(location: 3, length: 4))
        XCTAssertEqual(view.text, body)
        XCTAssertEqual(view.textStorage.attribute(.font, at: body.utf16.count - 1, effectiveRange: nil) as? UIFont,
                       view.textStorage.attribute(.font, at: 0, effectiveRange: nil) as? UIFont)
        XCTAssertNotNil(view.textLayoutManager, "Coloring must not switch the view to TextKit 1")
    }

    @MainActor
    func testColorFollowsOutsideChanges() {
        let (view, coordinator) = editor("Mine.\n\n" + signature)
        coordinator.apply("Hello Maya,\n\nMine.\n\n-- \nAlex", to: view)
        XCTAssertEqual(colored(view), ["-- \nAlex"])

        coordinator.apply("Hello Maya,\n\nMine.\n\nAlex", to: view)
        XCTAssertEqual(colored(view), [])
        XCTAssertNotEqual(view.typingAttributes[.foregroundColor] as? UIColor, BodySignature.color)
    }

    @MainActor
    func testTypingAboveTheSignatureStaysInTheMessageColor() {
        let (view, coordinator) = editor("\n\n" + signature)
        view.selectedRange = NSRange(location: 0, length: 0)
        view.insertText("Hello")
        coordinator.markSignature(in: view)
        XCTAssertEqual(view.text, "Hello\n\n" + signature)
        XCTAssertEqual(colored(view), [signature])
    }

    @MainActor
    func testUnchangedTextIsNotEditedAgain() {
        let (view, coordinator) = editor("Mine.\n\n" + signature)
        let edited = expectation(forNotification: NSTextStorage.didProcessEditingNotification, object: view.textStorage)
        edited.isInverted = true
        coordinator.markSignature(in: view)
        wait(for: [edited], timeout: 0.1)
    }

    @MainActor
    func testLeavesMarkedTextAlone() {
        let (view, coordinator) = editor("Mine.\n\n--")
        XCTAssertEqual(colored(view), ["--"])
        view.selectedRange = NSRange(location: view.textStorage.length, length: 0)
        view.setMarkedText("ni", selectedRange: NSRange(location: 2, length: 0))
        coordinator.markSignature(in: view)
        XCTAssertNotNil(view.markedTextRange)
        view.unmarkText()
        coordinator.markSignature(in: view)
        XCTAssertEqual(view.text, "Mine.\n\n--ni")
        XCTAssertEqual(colored(view), [])
    }

    @MainActor
    func testMarkedTextIsSavedButCannotBeSentOrReplaced() {
        let handle = BodyEditorHandle()
        let (view, coordinator) = editor("Hello ", handle: handle)
        var saved = ""
        coordinator.onEdit = { saved = $0 }
        coordinator.textViewDidBeginEditing(view)
        view.selectedRange = NSRange(location: view.textStorage.length, length: 0)
        view.setMarkedText("ni", selectedRange: NSRange(location: 2, length: 0))
        coordinator.textViewDidChange(view)
        XCTAssertEqual(saved, "Hello ni")
        XCTAssertFalse(handle.isReady(for: saved))

        let selection = view.selectedRange
        XCTAssertFalse(handle.insert("Snippet"))
        coordinator.apply(saved + "\n\n" + signature, to: view)
        coordinator.apply("Suggested message", to: view)
        XCTAssertNotNil(view.markedTextRange)
        XCTAssertEqual(view.selectedRange, selection)
        XCTAssertEqual(view.text, "Hello ni")

        view.setMarkedText("你", selectedRange: NSRange(location: 1, length: 0))
        view.unmarkText()
        coordinator.textViewDidChange(view)
        XCTAssertEqual(saved, "Hello 你")
        XCTAssertTrue(handle.isReady(for: saved))
        coordinator.apply(saved + "\n\n" + signature, to: view)
        XCTAssertEqual(view.text, "Hello 你\n\n" + signature)
    }

    @MainActor
    func testBlockedReplacementLeavesUndoHistoryIntact() {
        final class UndoTextView: UITextView {
            var history: UndoManager?
            override var undoManager: UndoManager? { history }
        }
        let view = UndoTextView()
        let coordinator = BodyEditor.Coordinator(handle: BodyEditorHandle(), onEdit: { _ in })
        view.setMarkedText("ni", selectedRange: NSRange(location: 2, length: 0))
        XCTAssertNotNil(view.markedTextRange)
        let history = UndoManager()
        history.groupsByEvent = false
        history.beginUndoGrouping()
        history.registerUndo(withTarget: view) { _ in }
        history.setActionName("Previous edit")
        history.endUndoGrouping()
        history.groupsByEvent = true
        view.history = history

        coordinator.apply("Suggested message", to: view)
        XCTAssertTrue(history.canUndo)
        XCTAssertEqual(history.undoActionName, "Previous edit")
    }

    @MainActor
    func testFinalInputBeforeEndEditingSurvivesRedrawAndIsSavedOnce() {
        let handle = BodyEditorHandle()
        let (view, coordinator) = editor("First", handle: handle)
        var edits: [String] = []
        coordinator.onEdit = { edits.append($0) }
        coordinator.textViewDidBeginEditing(view)
        // Simulate a final transcription arriving without a change callback.
        view.delegate = nil
        view.text = "First sentence."
        view.delegate = coordinator
        XCTAssertFalse(handle.isReady(for: "First"))
        coordinator.apply("First", to: view)
        coordinator.apply("Suggested message", to: view)
        XCTAssertEqual(view.text, "First sentence.")
        coordinator.textViewDidEndEditing(view)
        XCTAssertEqual(edits, ["First sentence."])
        XCTAssertTrue(handle.isReady(for: "First sentence."))

        coordinator.textViewDidBeginEditing(view)
        coordinator.apply("First sentence.\n\n" + signature, to: view)
        coordinator.textViewDidEndEditing(view)
        XCTAssertEqual(edits, ["First sentence."])
    }

    @MainActor
    func testColorAdaptsToAppearanceAndContrast() {
        func resolved(_ style: UIUserInterfaceStyle, _ contrast: UIAccessibilityContrast) -> UIColor {
            BodySignature.color.resolvedColor(with: UITraitCollection {
                $0.userInterfaceStyle = style
                $0.accessibilityContrast = contrast
            })
        }
        let colors = [resolved(.light, .normal), resolved(.light, .high), resolved(.dark, .normal), resolved(.dark, .high)]
        XCTAssertEqual(Set(colors).count, 4)
    }
    #endif
}
