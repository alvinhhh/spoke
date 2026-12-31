import SwiftUI

enum EditingOutcome: Equatable {
    case finished
    /// An archive or other list change was refused. The workspace shows why.
    case editFailed
    case outboxFailed
    /// The open draft isn't in the local store.
    case draftFailed
    case pendingInput(ComposerInput.Hold)
    /// A delivery was still in progress when quit timed out.
    case sending
    /// The store hasn't answered yet.
    case slow
}

extension Workspace {
    /// Waits for accepted inbox and Outbox changes, then saves the open draft.
    @discardableResult
    func finishEditing() async -> EditingOutcome {
        var outcome = EditingOutcome.finished
        while !Task.isCancelled {
            if !(await waitForEdits()) { outcome = .editFailed }
            if pendingOutboxEdits > 0 || editor?.busy == true {
                // Undo may reopen a draft or replace the editor while we wait.
                do { try await Task.sleep(for: .milliseconds(20)) } catch { return .slow }
                continue
            }
            guard let session = editor, !session.submitted, !session.inOutbox else { return outcome }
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
                if editor === session, !session.busy, !hasPendingEdits, pendingOutboxEdits == 0,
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
               stopDelivery: @escaping @MainActor () -> Bool = { true },
               answer: @escaping @MainActor (EditingOutcome) -> Void) -> Bool {
        guard current == nil else { return false }
        let id = UUID()
        current = id
        var waitingForDelivery = false
        let deadline = Task {
            try await Task.sleep(for: limit)
            settle(id, waitingForDelivery ? .sending : .slow, answer)
        }
        Task {
            while current == id {
                waitingForDelivery = false
                let outcome = await work()
                // A late save cannot shut off delivery after quit timed out.
                guard current == id else { return }
                if outcome != .finished || stopDelivery() {
                    deadline.cancel()
                    settle(id, outcome, answer)
                    return
                }
                // Save any edits made while the server was answering.
                waitingForDelivery = true
                try await Task.sleep(for: .milliseconds(100))
            }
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
    private var opening: Task<Void, Never>?
    private var mailUpdates: Task<Void, Never>?
    private var connection: MailConnection?
    private var checkingQuit = false
    private let attempt: LeaveAttempt
    private let stopDelivery: @MainActor (MailEngine) -> Bool

    override convenience init() { self.init(attempt: LeaveAttempt()) }

    init(attempt: LeaveAttempt, stopDelivery: @escaping @MainActor (MailEngine) -> Bool = { $0.tryStopDelivery() }) {
        self.attempt = attempt
        self.stopDelivery = stopDelivery
        super.init()
    }

    func attach(_ workspace: Workspace, showWindow: @escaping () -> Void) {
        self.workspace = workspace
        self.showWindow = showWindow
    }

    func openMailbox(background: Bool,
                     start: @escaping @MainActor (Workspace, Bool) async -> Void = { await $0.start(background: $1) }) async {
        guard let workspace else { return }
        if let opening {
            await opening.value
            return
        }
        // Closing a window cancels its view task. Opening the shared mail
        // store must survive that cancellation, just like the refresh loop.
        let launch = Task { @MainActor in await start(workspace, background) }
        opening = launch
        await launch.value
        opening = nil
        resumeMail()
    }

    /// The inbox can be closed and reopened many times during one app launch.
    func keepMailUpdated() {
        guard mailUpdates == nil else { return }
        connection = MailConnection { [weak self] in self?.resumeMail() }
        NSWorkspace.shared.notificationCenter.addObserver(
            self, selector: #selector(didWake(_:)), name: NSWorkspace.didWakeNotification, object: nil)
        mailUpdates = Task { [weak self] in
            while !Task.isCancelled, let mail = self?.workspace {
                do { try await Task.sleep(for: mail.nextMailTick) } catch { break }
                if mail.syncsForAlerts || !NSApp.isActive {
                    await mail.backgroundMailTick()
                } else {
                    await mail.tick()
                }
            }
        }
    }

    @objc private func didWake(_ notification: Notification) { resumeMail() }

    private func resumeMail() {
        guard let workspace else { return }
        workspace.checkForMail(background: workspace.syncsForAlerts || !NSApp.isActive, returning: true)
    }

    func applicationWillTerminate(_ notification: Notification) {
        mailUpdates?.cancel()
        connection?.stop()
        NSWorkspace.shared.notificationCenter.removeObserver(self)
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        confirmPendingMail({ due in
            let alert = NSAlert()
            alert.messageText = "Quit with mail waiting to send?"
            let now = Date.now
            let deadline = due > now ? "Next send: \(due.deliveryTime(relativeTo: now)). " : ""
            alert.informativeText = deadline + "If you quit, Spoke will wait until you reopen it to send. You can close the window and leave Spoke running."
            alert.addButton(withTitle: "Keep Running")
            alert.addButton(withTitle: "Quit Anyway")
            return alert.runModal() == .alertSecondButtonReturn
        }, reply: { sender.reply(toApplicationShouldTerminate: $0) })
    }

    func confirmPendingMail(_ quitAnyway: @escaping @MainActor (Date) -> Bool,
                            reply: @escaping @MainActor (Bool) -> Void) -> NSApplication.TerminateReply {
        guard let workspace, workspace.engine != nil, !workspace.isSample else { return requestQuit(reply: reply) }
        guard !checkingQuit else { return .terminateCancel }
        checkingQuit = true
        Task {
            let complete: @MainActor (Bool) -> Void = { [self] allow in
                checkingQuit = false
                reply(allow)
            }
            if let due = await workspace.nextQueuedSend(), !quitAnyway(due) {
                complete(false)
                return
            }
            let result = requestQuit(reply: complete)
            if result != .terminateLater { complete(result == .terminateNow) }
        }
        return .terminateLater
    }

    func requestQuit(reply: @escaping @MainActor (Bool) -> Void) -> NSApplication.TerminateReply {
        guard let workspace, let engine = workspace.engine else { return .terminateNow }
        let failures = workspace.editFailures
        let outboxFailures = workspace.outboxFailures
        let started = attempt.begin({
            let outcome = await workspace.finishEditing()
            guard outcome == .finished else { return outcome }
            guard workspace.engine === engine else { return .slow }
            guard workspace.outboxFailures == outboxFailures else { return .outboxFailed }
            return workspace.editFailures == failures ? .finished : .editFailed
        }, stopDelivery: { [stopDelivery] in stopDelivery(engine) }) { [weak self] outcome in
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
        case .outboxFailed:
            let text = "Couldn’t save an Outbox change. Check Outbox and Sent before quitting."
            if let editor { editor.failure = text }
            else if failure == nil { failure = text }
        case .draftFailed:
            editor?.failure = editor?.needsRecovery == true
                ? "The draft changed elsewhere. Save a copy to keep your version, then quit again."
                : "Couldn’t save the draft. It’s still open. Quit again to retry."
        case .sending:
            let message = "A message is still sending. Quit again after it finishes."
            if let editor { editor.failure = message } else { failure = message }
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
        let save = Task {
            async let finish = finishEditing()
            await scheduleRefresh(sendAt: await nextQueuedSend())
            _ = await finish
        }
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
