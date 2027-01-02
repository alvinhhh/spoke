import AppKit
import Observation
import SwiftUI
import XCTest
@testable import Spoke

/// Accepts a suggestion in the composer itself, in a window that is never shown. The writer, the
/// check and the outbox are made up.
@MainActor
final class SuggestionAcceptanceTests: XCTestCase {
    @MainActor @Observable
    fileprivate final class Host {
        static let own = "Mine.", kept = "\n\n-- \nSam\n\n> USD 650?"
        var draft = ComposeDraft(
            id: "d1", accountId: "work", threadId: "t1", to: "dana@example.com", subject: "Quote", body: own + kept)
        var version = "v1"
        var allowed = true
        var tool = WritingTool.templates
        var status = ComposerStatus()
        @ObservationIgnored var saved: [ComposeDraft] = []
        @ObservationIgnored var queued = 0
        @ObservationIgnored var requests = 0
        @ObservationIgnored var checks = 0
        @ObservationIgnored var dismissals = 0
        @ObservationIgnored private var gate: CheckedContinuation<Void, Error>?

        func request(_ request: SuggestionRequest) throws -> AsyncThrowingStream<SuggestionEvent, Error> {
            requests += 1
            let split = try XCTUnwrap(
                DraftSplit(of: draft.body, message: "Suggested", text: "Suggested" + Self.kept))
            return AsyncThrowingStream { $0.yield(.split(split)); $0.finish() }
        }

        /// Waits for the test, even if it was canceled.
        func check() async throws {
            checks += 1
            try await withCheckedThrowingContinuation { gate = $0 }
        }

        func finishCheck(_ result: Result<Void, Error> = .success(())) {
            gate?.resume(with: result)
            gate = nil
        }
    }

    private struct Composer: View {
        @Bindable var host: Host
        let input: ComposerInput
        let prepared: Bool

        var body: some View {
            let version = host.version
            ComposerView(
                draft: $host.draft, input: input,
                identities: [ComposerIdentity(accountId: "work", label: "Work", name: "Sam", address: "sam@example.com")],
                status: host.status,
                assistance: ComposerAssistance(
                    access: .allowed(destination: "local templates", sharedContext: nil),
                    tool: host.tool, tools: [host.tool], threadVersion: version, prepared: prepared,
                    request: { try host.request($0) }, check: { _, _, _ in try await host.check() },
                    isCurrent: { host.version == version && host.allowed && host.status.outbox.allowsEditing },
                    dismiss: { host.dismissals += 1 }),
                actions: ComposerActions(
                    autosave: { host.saved.append($0) }, queueSend: { _ in host.queued += 1 },
                    cancelSend: {}, close: {}, discard: { _ in }))
        }
    }

    private let input = ComposerInput()
    private var host: Host!
    private var window: NSWindow!

    override func setUp() async throws {
        host = Host()
        window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1_000, height: 640), styleMask: [.titled], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
    }

    private func showComposer(prepared: Bool) {
        window.contentView = NSHostingView(rootView: Composer(host: host, input: input, prepared: prepared))
        window.contentView?.layoutSubtreeIfNeeded()
    }

    override func tearDown() async throws {
        host.finishCheck()
        window.contentView = nil
        window.close()
    }

    private func press(_ command: ComposerCommand) throws {
        var flags: NSEvent.ModifierFlags = []
        if command.modifiers.contains(.command) { flags.insert(.command) }
        if command.modifiers.contains(.shift) { flags.insert(.shift) }
        if command.modifiers.contains(.option) { flags.insert(.option) }
        if command.modifiers.contains(.control) { flags.insert(.control) }
        let key = String(command.key.character)
        let event = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: window.windowNumber,
            context: nil, characters: key, charactersIgnoringModifiers: key, isARepeat: false, keyCode: 0))
        _ = window.performKeyEquivalent(with: event)
    }

    private func settle() async { try? await Task.sleep(for: .milliseconds(150)) }

    /// Presses the shortcut until the review is on screen and takes it.
    private func acceptAndWaitForCheck(line: UInt = #line) async throws {
        showComposer(prepared: true)
        let deadline = Date().addingTimeInterval(15)
        while host.checks == 0, Date() < deadline {
            window.contentView?.layoutSubtreeIfNeeded()
            if host.requests > 0 { try press(.acceptSuggestion) }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertEqual(host.checks, 1, line: line)
        XCTAssertEqual(host.draft.body, Host.own + Host.kept, "Nothing changes before the check", line: line)
    }

    func testCommandJStartsTypingInThePromptWithoutEditingOrSubmitting() async throws {
        showComposer(prepared: false)
        await settle()
        let field = try XCTUnwrap(input.body.formatting.view)
        XCTAssertTrue(window.makeFirstResponder(field))
        let before = host.draft
        let key = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: [.command], timestamp: 0, windowNumber: window.windowNumber,
            context: nil, characters: "j", charactersIgnoringModifiers: "j", isARepeat: false, keyCode: 38))
        XCTAssertTrue(window.performKeyEquivalent(with: key))
        await settle()
        let editor = try XCTUnwrap(window.firstResponder as? NSTextView)
        XCTAssertFalse(editor === field)
        editor.insertText("Reply yes, Friday works.", replacementRange: NSRange(location: NSNotFound, length: 0))
        await settle()
        XCTAssertEqual(editor.string, "Reply yes, Friday works.")
        XCTAssertEqual(host.draft, before)
        XCTAssertEqual(host.queued, 0)
        XCTAssertEqual(host.requests, 0)
    }

    func testPastingAnImageBeforeTheSignatureUndoesAndRedoesTheAttachmentWithTheText() async throws {
        showComposer(prepared: false)
        await settle()
        let field = try XCTUnwrap(input.body.formatting.view)
        XCTAssertTrue(window.makeFirstResponder(field))
        let selection = NSRange(location: Host.own.utf16.count, length: 0)
        field.setSelectedRange(selection)
        var original = host.draft
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 1, pixelsHigh: 1,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.setColor(.systemBlue, atX: 0, y: 0)
        board.declareTypes([.png], owner: nil)
        XCTAssertTrue(board.setData(try XCTUnwrap(bitmap.representation(using: .png, properties: [:])), forType: .png))
        XCTAssertTrue(field.readSelection(from: board))
        let deadline = Date().addingTimeInterval(5)
        while input.imports.isLoading && Date() < deadline { try await Task.sleep(for: .milliseconds(20)) }
        await settle()
        var pasted = host.draft
        XCTAssertEqual(pasted.revision, original.revision + 1)
        XCTAssertEqual(pasted.body, Host.own + "\u{fffc}" + Host.kept)
        XCTAssertEqual(pasted.formatting, [DraftFormat(start: selection.location, length: 1, image: 0)])
        XCTAssertEqual(pasted.attachments.count, 1)
        XCTAssertEqual(host.saved.last?.body, pasted.body)
        let undo = try XCTUnwrap(field.undoManager)
        undo.undo()
        await settle()
        original.revision = pasted.revision + 1
        XCTAssertEqual(host.draft, original)
        undo.redo()
        await settle()
        pasted.revision = original.revision + 1
        XCTAssertEqual(host.draft, pasted)
        XCTAssertEqual(host.queued, 0)
        XCTAssertEqual(host.requests, 0)
    }

    private func shortcut(_ key: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = .command) async throws {
        let event = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: window.windowNumber,
            context: nil, characters: key, charactersIgnoringModifiers: key, isARepeat: false, keyCode: code))
        XCTAssertTrue(window.performKeyEquivalent(with: event), "Did not handle \(key)")
        await settle()
        XCTAssertEqual(host.queued, 0)
        XCTAssertEqual(host.requests, 0)
    }

    func testWindowRoutesFormattingAndLinkKeysToTheDraft() async throws {
        showComposer(prepared: false)
        await settle()
        let field = try XCTUnwrap(input.body.formatting.view)
        XCTAssertTrue(window.makeFirstResponder(field))
        field.setSelectedRange(NSRange(location: 0, length: 4))
        try await shortcut("b", 11)
        XCTAssertTrue(input.body.formatting.current.contains(.bold))
        try await shortcut("i", 34)
        XCTAssertTrue(input.body.formatting.current.contains(.italic))
        try await shortcut("u", 32)
        XCTAssertTrue(input.body.formatting.current.contains(.underline))
        try await shortcut("X", 7, [.command, .shift])
        XCTAssertTrue(input.body.formatting.current.contains(.strike))
        try await shortcut("\\", 42)
        XCTAssertTrue((host.draft.formatting ?? []).isEmpty)
        try await shortcut("k", 40)
        let edit = try XCTUnwrap(input.body.formatting.link)
        XCTAssertEqual(edit.original, "Mine")
        XCTAssertTrue(input.body.formatting.finishLink(edit, label: "budget", destination: "https://example.test/details"))
        await settle()
        XCTAssertEqual(host.draft.body, "budget." + Host.kept)
        XCTAssertEqual(host.draft.formatting?.first?.link, "https://example.test/details")
        XCTAssertEqual(host.queued, 0)
        XCTAssertEqual(host.requests, 0)
    }

    func testWindowRoutesListAndAlignmentKeysWithoutChangingTheSignature() async throws {
        showComposer(prepared: false)
        await settle()
        let field = try XCTUnwrap(input.body.formatting.view)
        XCTAssertTrue(window.makeFirstResponder(field))
        field.setSelectedRange(NSRange(location: 0, length: 4))
        try await shortcut("&", 26, [.command, .shift])
        XCTAssertEqual(host.draft.body, "1. " + Host.own + Host.kept)
        try await shortcut("*", 28, [.command, .shift])
        XCTAssertEqual(host.draft.body, "• " + Host.own + Host.kept)
        try await shortcut("*", 28, [.command, .shift])
        XCTAssertEqual(host.draft.body, Host.own + Host.kept)
        try await shortcut("E", 14, [.command, .shift])
        XCTAssertEqual(host.draft.formatting?.first?.alignment, .center)
        try await shortcut("R", 15, [.command, .shift])
        XCTAssertEqual(host.draft.formatting?.first?.alignment, .right)
        try await shortcut("L", 37, [.command, .shift])
        XCTAssertEqual(host.draft.formatting?.first?.alignment, .left)
        XCTAssertEqual(host.draft.body, Host.own + Host.kept)
    }
    func testAcceptingChangesTheDraftOnceAndSendsNothing() async throws {
        try await acceptAndWaitForCheck()
        host.finishCheck()
        await settle()
        XCTAssertEqual(host.draft.body, "Suggested" + Host.kept)
        XCTAssertEqual(host.saved.map(\.body), ["Suggested" + Host.kept])
        XCTAssertEqual(host.queued, 0)
    }

    func testANewMessageDuringTheCheckKeepsTheDraft() async throws {
        try await acceptAndWaitForCheck()
        host.version = "v2"
        // Resume in the same turn, before a SwiftUI update can cancel the task.
        host.finishCheck()
        await settle()
        XCTAssertEqual(host.draft.body, Host.own + Host.kept)
        XCTAssertTrue(host.saved.isEmpty)
    }

    func testRevocationDuringTheCheckKeepsTheDraft() async throws {
        try await acceptAndWaitForCheck()
        host.allowed = false
        host.finishCheck()
        await settle()
        XCTAssertEqual(host.draft.body, Host.own + Host.kept)
        XCTAssertTrue(host.saved.isEmpty)
        XCTAssertEqual(host.queued, 0)
    }

    func testLockedOutboxDuringTheCheckKeepsTheDraft() async throws {
        try await acceptAndWaitForCheck()
        host.status.outbox = .sending
        host.finishCheck()
        await settle()
        XCTAssertEqual(host.draft.body, Host.own + Host.kept)
        XCTAssertTrue(host.saved.isEmpty)
        XCTAssertEqual(host.queued, 0)
    }

    func testHiddenDeviceCheckCannotOfferASpentSuggestion() async throws {
        host.tool = .device
        try await acceptAndWaitForCheck()
        let previous = host.dismissals
        try press(.suggest)
        host.finishCheck()
        await settle()
        XCTAssertGreaterThan(host.dismissals, previous)
        try press(.suggest)
        await settle()
        try press(.acceptSuggestion)
        await settle()
        XCTAssertEqual(host.checks, 1)
        XCTAssertTrue(host.saved.isEmpty)
        XCTAssertEqual(host.queued, 0)
    }

    func testHidingTheReviewDuringTheCheckKeepsTheDraft() async throws {
        try await acceptAndWaitForCheck()
        try press(.suggest)
        await settle()
        host.finishCheck()
        await settle()
        XCTAssertEqual(host.draft.body, Host.own + Host.kept)
        XCTAssertTrue(host.saved.isEmpty)
    }

    func testChangedRecipientsDuringTheCheckKeepTheDraft() async throws {
        try await acceptAndWaitForCheck()
        host.draft.to = "robin@example.com"
        host.finishCheck()
        await settle()
        XCTAssertEqual(host.draft.body, Host.own + Host.kept)
        XCTAssertEqual(host.draft.to, "robin@example.com")
        XCTAssertTrue(host.saved.isEmpty)
    }
}
