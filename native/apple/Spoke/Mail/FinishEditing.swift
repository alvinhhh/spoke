import SwiftUI

enum EditingOutcome: Equatable {
    case finished
    /// An archive or other list change was refused. The workspace shows why.
    case editFailed
    /// The open draft isn't in the local store.
    case draftFailed
    case pendingInput(ComposerInput.Hold)
    /// The store hasn't answered yet.
    case slow
}

extension Workspace {
    /// Waits for accepted list changes, then saves the open draft. Never queues a message.
    @discardableResult
    func finishEditing() async -> EditingOutcome {
        var outcome = EditingOutcome.finished
        while !Task.isCancelled {
            if !(await waitForEdits()) { outcome = .editFailed }
            guard let session = editor else { return outcome }
            if session.busy {
                // An accepted send, discard or close must finish before we leave.
                do { try await Task.sleep(for: .milliseconds(20)) } catch { return .slow }
                continue
            }
            guard !session.submitted, !session.inOutbox else { return outcome }
            #if os(macOS)
            if let hold = session.input.hold(for: session.draft.body) { return .pendingInput(hold) }
            #else
            // Retain the background task while a chosen file is being read.
            // Flush any autosaved edits before waiting for the next revision.
            if session.input.imports.isLoading {
                let revision = session.draft.revision
                if revision > 0 { try? await session.flush() }
                while editor === session, !session.busy, session.input.imports.isLoading,
                      session.draft.revision == revision {
                    do { try await Task.sleep(for: .milliseconds(100)) } catch { return .slow }
                }
                continue
            }
            #endif
            guard session.draft.revision > 0 else { return outcome }
            let revision = session.draft.revision
            do {
                try await session.flush()
                // Saving yields to the main actor. An edit, send or replacement
                // composer accepted meanwhile needs its own chance to finish.
                if editor === session, !session.busy, !hasPendingEdits,
                   session.draft.revision == revision {
                    #if os(macOS)
                    if let hold = session.input.hold(for: session.draft.body) { return .pendingInput(hold) }
                    #else
                    if session.input.imports.isLoading { continue }
                    #endif
                    return outcome
                }
            } catch {
                if editor !== session || session.busy { continue }
                guard !session.needsRecovery, session.draft.revision != revision else { return .draftFailed }
            }
        }
        return .slow
    }
}

/// Gives each request to leave one answer, even if the store never replies.
@MainActor
final class LeaveAttempt {
    private let limit: Duration
    private var current: UUID?

    init(limit: Duration = .seconds(10)) { self.limit = limit }

    /// Returns false while an earlier request is still waiting.
    func begin(_ work: @escaping @MainActor () async -> EditingOutcome,
               answer: @escaping @MainActor (EditingOutcome) -> Void) -> Bool {
        guard current == nil else { return false }
        let id = UUID()
        current = id
        let deadline = Task {
            try await Task.sleep(for: limit)
            settle(id, .slow, answer)
        }
        Task {
            let outcome = await work()
            deadline.cancel()
            settle(id, outcome, answer)
        }
        return true
    }

    private func settle(_ id: UUID, _ outcome: EditingOutcome, _ answer: @MainActor (EditingOutcome) -> Void) {
        guard current == id else { return }
        current = nil
        answer(outcome)
    }
}

#if os(macOS)
// Only the composer leaves the quit decision to the delegate. Other
// sheets (including open panels and confirmation alerts) keep their policy.
struct ComposerQuitPolicy: NSViewRepresentable {
    final class Observer: NSView {
        private var previous: Bool?
        override func viewWillMove(toWindow newWindow: NSWindow?) {
            if let previous { window?.preventsApplicationTerminationWhenModal = previous }
            previous = newWindow?.preventsApplicationTerminationWhenModal
            newWindow?.preventsApplicationTerminationWhenModal = false
            super.viewWillMove(toWindow: newWindow)
        }
    }

    func makeNSView(context: Context) -> Observer { Observer(frame: .zero) }
    func updateNSView(_ view: Observer, context: Context) {}
}

/// Without a workspace, as in tests and before the window opens, the app quits at once.
@MainActor
final class QuitDelegate: NSObject, NSApplicationDelegate {
    private weak var workspace: Workspace?
    private var showWindow: () -> Void = {}
    private let attempt: LeaveAttempt

    override convenience init() { self.init(attempt: LeaveAttempt()) }

    init(attempt: LeaveAttempt) {
        self.attempt = attempt
        super.init()
    }

    func attach(_ workspace: Workspace, showWindow: @escaping () -> Void) {
        self.workspace = workspace
        self.showWindow = showWindow
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        requestQuit { sender.reply(toApplicationShouldTerminate: $0) }
    }

    func requestQuit(reply: @escaping @MainActor (Bool) -> Void) -> NSApplication.TerminateReply {
        guard let workspace, workspace.engine != nil else { return .terminateNow }
        let started = attempt.begin({ await workspace.finishEditing() }) { [weak self] outcome in
            reply(outcome == .finished)
            guard outcome != .finished else { return }
            self?.showWindow()
            workspace.explainStaying(outcome)
        }
        // The first request is still waiting and will answer for both.
        return started ? .terminateLater : .terminateCancel
    }
}

private extension Workspace {
    func explainStaying(_ outcome: EditingOutcome) {
        switch outcome {
        case .finished: break
        case .editFailed:
            let text = "An inbox change couldn’t be saved. Check the conversation and try again."
            if let editor { editor.failure = text }
            else if failure == nil { failure = text }
        case .pendingInput(let hold):
            editor?.failure = hold.rawValue
        case .draftFailed:
            editor?.failure = editor?.needsRecovery == true
                ? "The draft changed elsewhere. Save a copy to keep your version, then quit again."
                : "Couldn’t save the draft. It’s still open. Quit again to retry."
        case .slow:
            let message = "Still saving your changes. Wait a moment, then quit again."
            if let editor { editor.failure = message } else { failure = message }
        }
    }
}
#else
extension Workspace {
    /// Asks iOS for a little time so the last edits are stored before the app is suspended.
    func finishEditingInBackground() {
        let save = Task { await finishEditing() }
        let time = BackgroundTime(expired: { save.cancel() })
        Task {
            _ = await save.value
            time.end()
        }
    }
}

@MainActor
private final class BackgroundTime {
    private var id = UIBackgroundTaskIdentifier.invalid

    init(expired: @escaping @MainActor () -> Void) {
        id = UIApplication.shared.beginBackgroundTask(withName: "Save mail edits") { [weak self] in
            expired()
            self?.end()
        }
    }

    func end() {
        guard id != .invalid else { return }
        let ending = id
        id = .invalid
        UIApplication.shared.endBackgroundTask(ending)
    }
}
#endif
