import SwiftUI
import Network
#if os(iOS)
import BackgroundTasks
#endif

#if os(macOS) && !SPOKE_TEST_HOST && !SPOKE_BENCHMARK && !SPOKE_CALLBACK_PROBE
@main
enum MailApp {
    @MainActor static func main() {
        guard !MailRun.sampleRequested(arguments: ProcessInfo.processInfo.arguments,
                                        identifier: Bundle.main.bundleIdentifier) else { return }
        let current = ProcessInfo.processInfo.processIdentifier
        let running = NSWorkspace.shared.runningApplications.contains { app in
            app.processIdentifier != current && app.isFinishedLaunching && !app.isTerminated
                && MailLaunch.isMailbox(app.bundleIdentifier)
        }
        guard !running else { return }
        let lock = FileManager.default.temporaryDirectory.appendingPathComponent("org.spoke.mail.mac.lock")
        MailLaunch.withExclusiveAccess(at: lock) { SpokeApp.main() }
    }
}
#endif

#if !os(macOS) || SPOKE_TEST_HOST || SPOKE_BENCHMARK || SPOKE_CALLBACK_PROBE
@main
#endif
struct SpokeApp: App {
    #if os(macOS) && SPOKE_TEST_HOST
    // Hosted tests need the AppKit run loop, but no mail window, menus or saved session.
    @MainActor static func main() {
        let app = NSApplication.shared
        app.setActivationPolicy(.prohibited)
        app.run()
    }
    #endif
    #if SPOKE_BENCHMARK
    private let started = DispatchTime.now().uptimeNanoseconds
    #endif
    #if os(macOS)
    @ObservedObject private var updates = MacUpdates.shared
    @State private var presentingReleases = false
    @AppStorage("showMailboxSidebar") private var mailboxes = true
    @FocusedValue(\.contactSidebar) private var contact
    @AppStorage("readerBesideList") private var split = false
    #if !SPOKE_BENCHMARK
    @NSApplicationDelegateAdaptor(QuitDelegate.self) private var quit
    @Environment(\.openWindow) private var openWindow
    #endif
    #endif
    @State private var model: Workspace
    @Environment(\.scenePhase) private var phase

    init() {
        let workspace = Workspace()
        _model = State(initialValue: workspace)
        // Install before launch finishes. The development store choice can still be pending.
        if !MailRun.testHost, MailRun.needsChoice || ReminderAlerts.Store.current != nil {
            SystemAlertCenter.shared.workspace = workspace
        }
    }

    var body: some Scene {
        #if os(macOS)
        // Closing a single Window also quits the app. A group keeps delivery
        // running. Use the same value when bringing the inbox back to the front.
        WindowGroup("Spoke", id: "main", for: String.self) { _ in
            content.frame(minWidth: 916, minHeight: 570)
                .task { updates.start() }
                .sheet(isPresented: $presentingReleases) { ReleaseHistory() }
        } defaultValue: { "inbox" }
            .defaultSize(width: 1280, height: 805)
            .windowStyle(.hiddenTitleBar)
            .commands {
                CommandGroup(after: .appInfo) {
                    if MacUpdates.supported {
                        Button(updates.action) { updates.check() }
                    }
                    Button("What’s New") { presentingReleases = true }
                }
                CommandGroup(replacing: .newItem) {
                    Button("New message") { MailCommand.compose.run(in: model) }.keyboardShortcut("n").disabled(!model.connected || model.editor != nil || !model.browsingMailboxes)
                    Button("Search mail") { MailCommand.search.run(in: model) }.keyboardShortcut("f").disabled(!model.connected || model.editor != nil || !model.browsingMailboxes)
                    Button("Commands") { model.showingCommands.toggle() }
                        .keyboardShortcut("k")
                        .disabled(!model.connected || model.editor != nil || (!model.browsingMailboxes && !model.showingCommands))
                    Button("Refresh mail") { model.refresh(); model.reload() }.keyboardShortcut("r").disabled(!model.connected || model.editor != nil || model.sheet != nil)
                }
                CommandMenu("Mailbox") {
                    AccountChoices(model: model, shortcuts: true)
                }
                CommandGroup(after: .toolbar) {
                    Toggle("Mailbox sidebar", isOn: $mailboxes)
                        .keyboardShortcut("b")
                        .disabled(!model.connected || model.editor != nil || !model.browsingMailboxes)
                    Toggle("Contact sidebar", isOn: contact ?? .constant(false))
                        .keyboardShortcut(".")
                        .disabled(contact == nil || !model.connected || (model.editor != nil && model.editor?.replyThread == nil) || model.sheet != nil)
                    Toggle("Reading pane", isOn: $split)
                        .keyboardShortcut("2", modifiers: [.command, .option])
                        .disabled(!model.connected || model.editor != nil || model.sheet != nil)
                }
                CommandGroup(replacing: .appSettings) {
                    Button("Accounts and settings…") { MailCommand.settings.run(in: model) }.keyboardShortcut(",").disabled(!model.connected || model.editor != nil || !model.browsingMailboxes)
                }
            }
        #elseif SPOKE_CALLBACK_PROBE
        WindowGroup { CallbackCheck() }
        #else
        WindowGroup { content }
            #if !SPOKE_BENCHMARK
            .backgroundTask(.appRefresh(MailRefreshSchedule.identifier)) {
                await model.backgroundRefresh()
            }
            #endif
        #endif
    }

    private var content: some View {
        #if !SPOKE_BENCHMARK
        let tap = phase == .active ? model.readyReminderTap : nil
        #endif
        return RootView()
            .environment(model)
            #if !SPOKE_BENCHMARK
            .task(id: tap) {
                guard let tap, let alerts = model.alerts, let store = ReminderAlerts.Store.current else { return }
                await model.openReminderTap(tap, store: store, alerts: alerts)
            }
            .onOpenURL { if MailRun.usesCredentials { _ = NativeIdentity.handle(url: $0) } }
            #if os(macOS)
            .onDisappear {
                guard !MailRun.testHost else { return }
                model.syncsForAlerts = true
                model.draftListVisibility(active: false)
                Task { await model.finishEditing() }
            }
            #endif
            .onChange(of: phase) {
                guard !MailRun.testHost else { return }
                model.draftListVisibility(active: phase != .background)
                #if os(macOS)
                model.syncsForAlerts = phase != .active
                #endif
                if phase == .active {
                    Task {
                        if let engine = model.engine {
                            model.checkForMail(background: false, returning: true)
                            if MailRun.usesCredentials { try? await model.access.reconcile(engine: engine) }
                        } else {
                            await model.start()
                        }
                        await model.tick()
                    }
                } else if phase == .background {
                    #if os(macOS)
                    Task { await model.finishEditing() }
                    #else
                    model.finishEditingInBackground()
                    #endif
                }
            }
            #endif
            .task {
                guard !MailRun.testHost else { return }
                #if SPOKE_BENCHMARK
                await InboxBenchmark.shared.run(model, started: started)
                return
                #else
                #if os(macOS)
                let showMainWindow = { [openWindow] in
                    NSApp.activate()
                    openWindow(id: "main", value: "inbox")
                }
                quit.attach(model, showWindow: showMainWindow)
                model.showReminderWindow = showMainWindow
                model.syncsForAlerts = phase != .active
                model.draftListVisibility(active: phase != .background)
                quit.keepMailUpdated()
                await quit.openMailbox(background: phase == .background)
                #else
                await model.start(background: phase == .background)
                let monitor = MailConnection { [model] in
                    if phase == .active { model.checkForMail(background: false, returning: true) }
                }
                defer { monitor.stop() }
                do {
                    while !Task.isCancelled {
                        try await Task.sleep(for: model.nextMailTick)
                        if phase == .active { await model.tick() }
                    }
                } catch { }
                #endif
                #endif
            }
    }
}

/// Startup already requests mail. Changing routes can interrupt a request
/// even if the device never reports an offline interval.
@MainActor
final class MailConnection {
    enum Route: Sendable {
        case offline, wifi, ethernet, cellular, other

        init(_ path: NWPath) {
            if path.status != .satisfied { self = .offline }
            else if path.usesInterfaceType(.wiredEthernet) { self = .ethernet }
            else if path.usesInterfaceType(.wifi) { self = .wifi }
            else if path.usesInterfaceType(.cellular) { self = .cellular }
            else { self = .other }
        }

        func shouldRefresh(after previous: Route?) -> Bool {
            previous != nil && self != .offline && self != previous
        }
    }

    private let monitor = NWPathMonitor()
    private var route: Route?

    init(restored: @escaping @MainActor () -> Void) {
        monitor.pathUpdateHandler = { [weak self] path in
            let current = Route(path)
            DispatchQueue.main.async {
                guard let self else { return }
                let refresh = current.shouldRefresh(after: self.route)
                self.route = current
                if refresh { restored() }
            }
        }
        monitor.start(queue: DispatchQueue(label: "org.spoke.mail.connection"))
    }

    func stop() { monitor.cancel() }
}

#if os(macOS)
enum MailLaunch {
    static func isMailbox(_ identifier: String?) -> Bool {
        guard let identifier else { return false }
        return identifier == "org.spoke.mail.mac" || identifier == "org.spoke.mail.sample"
            || identifier.hasPrefix("org.spoke.mail.sample.")
    }

    static func withExclusiveAccess(at url: URL, run: () -> Void) {
        // macOS releases the lock on process exit, including an interrupted launch.
        let descriptor = open(url.path, O_CREAT | O_RDWR | O_CLOEXEC | O_NOFOLLOW, 0o600)
        guard descriptor >= 0 else { return }
        defer { close(descriptor) }
        guard flock(descriptor, LOCK_EX | LOCK_NB) == 0 else { return }
        run()
    }
}
#endif

#if os(iOS)
/// Submitting a second request with the same identifier replaces the first.
/// Read the system queue even after a relaunch and serialize overlapping requests.
@MainActor @Observable
final class MailRefreshSchedule {
    nonisolated static let identifier = "org.spoke.mail.refresh"

    private let pending: () async -> Date?
    private let submit: (Date) async throws -> Void
    @ObservationIgnored private var submission: Task<Void, Never>?
    private(set) var failedDeadline: Date?

    init(pending: @escaping () async -> Date?, submit: @escaping (Date) async throws -> Void) {
        self.pending = pending
        self.submit = submit
    }

    convenience init() {
        self.init(pending: Self.pendingDate, submit: Self.submitRequest)
    }

    private nonisolated static func pendingDate() async -> Date? {
        await withCheckedContinuation { result in
            BGTaskScheduler.shared.getPendingTaskRequests { requests in
                let refresh = requests.first { $0.identifier == identifier }
                result.resume(returning: refresh.map { $0.earliestBeginDate ?? .distantPast })
            }
        }
    }

    private nonisolated static func submitRequest(_ date: Date) async throws {
        let request = BGAppRefreshTaskRequest(identifier: identifier)
        request.earliestBeginDate = date
        try BGTaskScheduler.shared.submit(request)
    }

    func request(at now: Date = .now, sendAt: Date?) async {
        let previous = submission
        let task = Task {
            await previous?.value
            let next = Workspace.nextRefresh(at: now, sendAt: sendAt)
            let deadline = min(failedDeadline ?? next, next)
            if let existing = await pending(), existing <= deadline {
                failedDeadline = nil
                return
            }
            do {
                try await submit(deadline)
                failedDeadline = nil
            } catch {
                failedDeadline = deadline
            }
        }
        submission = task
        await task.value
    }
}

extension Workspace {
    static func nextRefresh(at now: Date, sendAt: Date?) -> Date {
        let regular = now.addingTimeInterval(15 * 60)
        guard let sendAt else { return regular }
        if sendAt <= now { return now.addingTimeInterval(60) }
        return min(sendAt, regular)
    }

    func scheduleRefresh(afterFailedStart: Bool = false, sendAt: Date? = nil) async {
        guard MailRun.usesCredentials, !isDemo else { return }
        guard afterFailedStart || alerts?.isWithdrawing == true || accounts.contains(where: { !$0.sample }) else { return }
        await refreshSchedule.request(sendAt: sendAt)
    }

    func backgroundRefresh() async {
        guard MailRun.usesCredentials, !isDemo else { return }
        await start(background: true)
        // Keep a future check even if the device is locked or iOS
        // suspends this check during a network request.
        await scheduleRefresh(afterFailedStart: engine == nil, sendAt: await nextQueuedSend())
        guard engine != nil, !Task.isCancelled else { return }
        await tick(allowRefresh: false)
        await AlertSync.afterBackgroundTick(alerts: alerts) {
            refresh(background: true)
            await waitForRefresh()
        }
        if let due = await nextQueuedSend() { await scheduleRefresh(sendAt: due) }
    }
}
#endif
