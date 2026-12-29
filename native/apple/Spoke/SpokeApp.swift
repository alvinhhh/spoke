import SwiftUI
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
        Window("Spoke", id: "main") { content.frame(minWidth: 916, minHeight: 570) }
            .defaultSize(width: 1280, height: 805)
            .windowStyle(.hiddenTitleBar)
            .commands {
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
            .backgroundTask(.appRefresh("org.spoke.mail.refresh")) {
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
            .onChange(of: phase) {
                guard !MailRun.testHost else { return }
                model.draftListVisibility(active: phase != .background)
                #if os(macOS)
                model.syncsForAlerts = phase != .active
                #endif
                if phase == .active {
                    Task {
                        if let engine = model.engine {
                            model.refresh()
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
                    model.scheduleRefresh()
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
                    openWindow(id: "main")
                }
                quit.attach(model, showWindow: showMainWindow)
                model.showReminderWindow = showMainWindow
                model.syncsForAlerts = phase != .active
                #endif
                await model.start(background: phase == .background)
                do {
                    while !Task.isCancelled {
                        let immediate = !model.outbox.isEmpty || model.editor?.inOutbox == true
                        try await Task.sleep(for: .seconds(immediate ? 1 : 5))
                        if phase == .active { await model.tick() }
                        #if os(macOS)
                        if phase != .active {
                            await model.deliverQueuedMail()
                            model.recoverSync()
                            model.checkAlerts()
                        }
                        #endif
                    }
                } catch { }
                #endif
            }
    }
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
extension Workspace {
    func scheduleRefresh(afterFailedStart: Bool = false) {
        guard MailRun.usesCredentials else { return }
        guard afterFailedStart || alerts?.isWithdrawing == true || accounts.contains(where: { !$0.sample }) else { return }
        let request = BGAppRefreshTaskRequest(identifier: "org.spoke.mail.refresh")
        request.earliestBeginDate = Date(timeIntervalSinceNow: 15 * 60)
        try? BGTaskScheduler.shared.submit(request)
    }

    func backgroundRefresh() async {
        guard MailRun.usesCredentials else { return }
        // A device may be locked. Keep the next refresh even if Keychain
        // refuses this one, without changing the accessibility of its keys.
        defer { scheduleRefresh(afterFailedStart: engine == nil) }
        await start(background: true)
        guard engine != nil, !Task.isCancelled else { return }
        await tick(allowRefresh: false)
        await AlertSync.afterBackgroundTick(alerts: alerts) {
            refresh(background: true)
            await waitForRefresh()
        }
    }
}
#endif
