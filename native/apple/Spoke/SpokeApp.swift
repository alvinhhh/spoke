import SwiftUI
#if os(iOS)
import BackgroundTasks
#endif

@main
struct SpokeApp: App {
    @State private var model = Workspace()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        #if os(macOS)
        Window("Spoke", id: "main") { content.frame(minWidth: 916, minHeight: 570) }
            .defaultSize(width: 1280, height: 805)
            .commands {
                CommandGroup(replacing: .newItem) {
                    Button("New message") { model.compose() }.keyboardShortcut("n").disabled(!model.connected || model.editor != nil)
                    Button("Search mail") { model.searchFocus = true }.keyboardShortcut("f").disabled(!model.connected || model.editor != nil)
                    Button("Commands") { model.sheet = .commands }.keyboardShortcut("k").disabled(!model.connected || model.editor != nil)
                    Button("Refresh mail") { model.refresh(); model.reload() }.keyboardShortcut("r").disabled(!model.connected)
                }
                CommandGroup(replacing: .appSettings) {
                    Button("Accounts and settings…") { model.sheet = .options }.keyboardShortcut(",").disabled(!model.connected || model.editor != nil)
                }
            }
        #else
        WindowGroup { content }
            .backgroundTask(.appRefresh("org.spoke.mail.refresh")) {
                await model.backgroundRefresh()
            }
        #endif
    }

    private var content: some View {
        RootView()
            .environment(model)
            .onOpenURL { _ = NativeIdentity.handle(url: $0) }
            .onChange(of: phase) {
                if phase == .active {
                    model.refresh()
                    Task { await model.tick() }
                } else if phase == .background {
                    Task { try? await model.editor?.flush() }
                    #if os(iOS)
                    model.scheduleRefresh()
                    #endif
                }
            }
            .task {
                if ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] != nil { return }
                await model.start()
                do {
                    while !Task.isCancelled {
                        let immediate = !model.outbox.isEmpty || model.editor?.inOutbox == true
                        try await Task.sleep(for: .seconds(immediate ? 1 : 5))
                        if phase == .active { await model.tick() }
                    }
                } catch { }
            }
    }
}

#if os(iOS)
extension Workspace {
    func scheduleRefresh() {
        guard accounts.contains(where: { !$0.sample }) else { return }
        let request = BGAppRefreshTaskRequest(identifier: "org.spoke.mail.refresh")
        request.earliestBeginDate = Date(timeIntervalSinceNow: 15 * 60)
        try? BGTaskScheduler.shared.submit(request)
    }

    func backgroundRefresh() async {
        await start()
        defer { scheduleRefresh() }
        await tick()
        refresh()
        await waitForRefresh()
    }
}
#endif
