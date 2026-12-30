#if os(iOS)
import SwiftUI

/// The connected workspace stays behind the cover. Neither the typed email
/// address nor the app's saved accounts are inputs to this session.
@MainActor
final class DemoInboxSession {
    let mail: Workspace
    let directory: URL
    private let suite: String

    private init() throws {
        let name = "SpokeDemo-" + UUID().uuidString
        guard let preferences = UserDefaults(suiteName: name) else { throw MailFailure(code: "storage") }
        mail = Workspace(demoPreferences: preferences)
        suite = name
        directory = FileManager.default.temporaryDirectory.appendingPathComponent(name, isDirectory: true)
    }

    static func open() async throws -> DemoInboxSession {
        let session = try DemoInboxSession()
        let engine = try await MailEngine.openDemo(directory: session.directory)
        session.mail.engine = engine
        do {
            try Task.checkCancellation()
            let _: [MailAccount] = try await engine.call(.init(op: "sample"), lane: .write)
            try await session.mail.loadAccounts()
            try Task.checkCancellation()
            session.mail.loading = false
            session.mail.reload()
            return session
        } catch {
            await session.close()
            throw error
        }
    }

    func close() async {
        guard let engine = mail.engine else { return }
        mail.engine = nil
        await mail.stopAccountWork()
        await engine.shutdown()
        mail.preferences.removePersistentDomain(forName: suite)
        await Task.detached(priority: .utility) { [directory] in
            try? FileManager.default.removeItem(at: directory)
        }.value
    }
}

struct DemoInbox: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var phase
    @State private var session: DemoInboxSession?
    @State private var failed = false
    @State private var attempt = 0

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Text("Messages stay in this demo.").font(.footnote)
                    .foregroundStyle(MailColor.muted).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
                Button("Exit demo") { dismiss() }
                    .font(.subheadline.weight(.semibold)).touchTarget()
                    .accessibilityIdentifier("demo.exit")
                    .accessibilityHint("Clears sample mail and returns to email setup.")
            }
            .padding(.horizontal, MobileInboxMetrics.margin)
            .background(MailColor.field)
            if let session {
                RootView()
                    .environment(session.mail)
                    .defaultAppStorage(session.mail.preferences)
            } else if failed {
                ContentUnavailableView {
                    Label("Couldn’t open the demo", systemImage: "tray")
                } actions: {
                    Button("Try again") { failed = false; attempt += 1 }
                }
            } else {
                ProgressView("Opening demo inbox…").frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .tint(MailColor.accent)
        .background(MailColor.paper)
        .task(id: attempt) {
            do {
                let demo = try await DemoInboxSession.open()
                session = demo
                while !Task.isCancelled {
                    let delay = demo.mail.outbox.isEmpty ? 5 : 1
                    do { try await Task.sleep(for: .seconds(delay)) } catch { break }
                    if phase == .active { await demo.mail.tick() }
                }
                session = nil
                await demo.close()
            } catch {
                if !Task.isCancelled { failed = true }
            }
        }
    }
}
#endif
