#if SPOKE_BENCHMARK
import SwiftUI
import Darwin

/// A separate development build. It only opens synthetic stores, never reads
/// account credentials and never runs a provider, timer or model request.
@MainActor @Observable
final class InboxBenchmark {
    static let shared = InboxBenchmark()

    private enum Goal {
        case list(String), message(MailKey), archived(UUID?, MailKey), restored(MailKey)

        func matches(_ content: BenchmarkContent) -> Bool {
            switch (self, content) {
            case let (.list(expected), .row(_, query, first)): first && expected == query
            case let (.message(expected), .message(key)): expected == key
            case let (.archived(previous, key), .notice(current, rows)):
                previous != current && !rows.isEmpty && !rows.contains(key)
            case let (.restored(expected), .row(actual, query, _)): expected == actual && query.isEmpty
            default: false
            }
        }
    }

    private struct Interval: Encodable {
        let startNs, endNs: UInt64
    }

    private struct Sample: Encodable {
        let name: String
        let serial, trial: Int
        let startNs, dispatchNs, drawNs, callbackNs, visibleNs, refreshNs: UInt64
        let predictedNs: UInt64
        let display: DisplayTrace?
        let applyThread, pushReader: Interval?
        let calls: [BenchmarkTiming.Call]
    }
    private struct Load: Codable {
        let accountId: String
        let messages, next: Int
        let debugAssertions: Bool
        let holdNs, waitNs, commitStartNs, commitEndNs: UInt64
        var startNs, endNs: UInt64?
    }
    private struct Window: Encodable, Equatable {
        let active, visible, readerBesideList, compactList: Bool
        let width, height, scale: Double

        @MainActor init() {
            #if os(macOS)
            let window = NSApp.mainWindow
            active = NSApp.isActive
            visible = window?.occlusionState.contains(.visible) == true && window?.isVisible == true
            scale = Double(window?.backingScaleFactor ?? 0)
            let size = window?.contentView?.bounds.size ?? .zero
            #else
            let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
                .first { $0.activationState == .foregroundActive }
            let window = scene?.keyWindow
            active = UIApplication.shared.applicationState == .active && scene != nil
            visible = window?.isHidden == false
            scale = Double(window?.screen.scale ?? 0)
            let size = window?.bounds.size ?? .zero
            #endif
            width = size.width
            height = size.height
            readerBesideList = UserDefaults.standard.bool(forKey: "readerBesideList")
            compactList = UserDefaults.standard.bool(forKey: "compactList")
        }

        var ready: Bool { active && visible && width > 0 && height > 0 && scale > 0 }
    }
    private struct Host: Encodable {
        let window: Window
        #if os(macOS)
        let platform = "macOS"
        #elseif targetEnvironment(simulator)
        let platform = "iOS Simulator"
        #else
        let platform = "iOS"
        #endif
        let machine: String
        let processor: String
        let memoryBytes: UInt64
        let cores: Int
        let thermalState: Int
        let lowPower: Bool
        let load: [Double]

        private static func sysctl(_ key: String) -> String {
            var size = 0
            guard sysctlbyname(key, nil, &size, nil, 0) == 0, (1...512).contains(size) else { return "unknown" }
            var bytes = [CChar](repeating: 0, count: size)
            guard sysctlbyname(key, &bytes, &size, nil, 0) == 0 else { return "unknown" }
            return String(cString: bytes)
        }

        @MainActor init() {
            window = Window()
            let info = ProcessInfo.processInfo
            #if os(macOS)
            machine = Self.sysctl("hw.model")
            processor = Self.sysctl("machdep.cpu.brand_string")
            var averages = [Double](repeating: 0, count: 3)
            let count = getloadavg(&averages, 3)
            load = count == 3 ? averages : []
            #else
            machine = Self.sysctl("hw.machine")
            processor = "arm64"
            load = []
            #endif
            memoryBytes = info.physicalMemory
            cores = info.activeProcessorCount
            thermalState = info.thermalState.rawValue
            lowPower = info.isLowPowerModeEnabled
        }
    }

    private struct Run: Encodable {
        let schema = 2
        #if targetEnvironment(simulator)
        let endpoint = "simulatorPresentation"
        #else
        let endpoint = "displayLinkTarget"
        #endif
        let build, fixture: String
        let swiftDebug, rustDebug: Bool
        let appStartNs, storeOpenNs: UInt64
        let startHost, endHost: Host
        let scenario: String
        let messages, rounds: Int
        let os: String
        let peakRSSBytes: Int64
        let raw: [Sample]
        let backfill: [Load]
        let failure: String?
    }
    private struct Seed: Encodable {
        let op = "benchmarkSeed"
        let perAccount: Int
    }
    private struct SeedResult: Codable {
        let messages, pageSize: Int
        let debugAssertions: Bool
    }
    private enum Issue: Error {
        case invalidWindow, debugBuild, appFailure, wrongPage
        case timeout, missingRow, wrongMessage, noChange, invalidFixture, loadStopped
        case invalidEngineTime, missingTimedCall(String), invalidFrameOrder
    }

    private let args = ProcessInfo.processInfo.arguments
    private var smoke: Bool { args.contains("--benchmark-smoke") }
    private var sync: Bool { args.contains("--benchmark-sync") }
    private var perAccount: Int { smoke ? 400 : 25_000 }
    private var rounds: Int { smoke ? 3 : 120 }
    private var scenario: String { sync ? "sync" : "idle" }
    private var serial = 0
    private var pending: Goal?
    @ObservationIgnored private var ran = false
    @ObservationIgnored private var complete: CheckedContinuation<BenchmarkFrame, Error>?
    @ObservationIgnored private var samples = [Sample]()
    @ObservationIgnored private var applyThread: Interval?
    @ObservationIgnored private var pushReader: Interval?
    @ObservationIgnored private var load = [Load]()
    @ObservationIgnored private var loadError = false
    @ObservationIgnored private var baseline: Window?
    @ObservationIgnored private var stopping = false
    @ObservationIgnored private var trial = -1
    @ObservationIgnored private var seed: UInt64 = 1_458_988
    @ObservationIgnored private var seedSync: UInt64 = 360_494
    @ObservationIgnored private var current = "prepare"
    private(set) var result: String?

    func requested(_ content: BenchmarkContent) -> Int? {
        pending?.matches(content) == true ? serial : nil
    }

    func applied(_ key: MailKey, from start: UInt64) {
        let end = BenchmarkTiming.now
        guard applyThread == nil, BenchmarkTiming.serial == serial,
              requested(.message(key)) != nil else { return }
        applyThread = Interval(startNs: start, endNs: end)
    }

    #if os(iOS)
    func pushed(_ key: MailKey?, from start: UInt64) {
        let end = BenchmarkTiming.now
        guard let key, pushReader == nil, requested(.message(key)) != nil else { return }
        pushReader = Interval(startNs: start, endNs: end)
    }
    #endif

    func displayed(_ number: Int, frame: BenchmarkFrame) {
        guard number == serial, let resume = complete else { return }
        complete = nil
        resume.resume(returning: frame)
    }

    private func check(_ model: Workspace) throws {
        guard !loadError else { throw Issue.loadStopped }
        guard model.failure == nil else { throw Issue.appFailure }
        guard BenchmarkTiming.valid else { throw Issue.invalidEngineTime }
    }

    private func measure(_ model: Workspace, _ name: String, target: Goal,
                         from: UInt64? = nil, _ action: () -> Void) async throws {
        current = name
        try check(model)
        guard Window() == baseline else { throw Issue.invalidWindow }
        let start: UInt64
        if let from { start = from }
        else { start = try await pause(model) }
        serial += 1
        let id = serial
        applyThread = nil
        pushReader = nil
        let deadline = Task {
            try? await Task.sleep(for: .seconds(20))
            if !Task.isCancelled && serial == id {
                complete?.resume(throwing: Issue.timeout)
                complete = nil
            }
        }
        defer { deadline.cancel(); pending = nil }
        var dispatched: UInt64 = 0
        let frame = try await withCheckedThrowingContinuation { c in
            complete = c
            BenchmarkTiming.$serial.withValue(id) {
                dispatched = BenchmarkTiming.now
                BenchmarkTiming.signpost("Input", id)
                pending = target
                action()
            }
        }
        // Do not change the screen before the predicted presentation.
        let now = BenchmarkTiming.now
        if frame.target > now { try await Task.sleep(nanoseconds: frame.target - now) }
        try check(model)
        guard Window() == baseline else { throw Issue.invalidWindow }
        let calls = BenchmarkTiming.calls(from: start, through: frame.draw, id: id)
        let owned = calls.filter { $0.own && $0.beginNs >= dispatched }
        let required: [String]
        switch target {
        case .message: required = ["thread"]
        case .list: required = ["list"]
        case .archived: required = ["mutate", "list"]
        case .restored: required = ["undo", "list"]
        }
        var cursor = dispatched
        for op in required {
            guard let call = owned.first(where: { $0.op == op && $0.beginNs >= cursor }) else {
                throw Issue.missingTimedCall(op)
            }
            if op == "list", call.limit != (name.hasSuffix(".paged") ? 200 : 60) || call.offset != 0 {
                throw Issue.wrongPage
            }
            cursor = call.endNs
        }
        guard start <= dispatched, dispatched <= frame.draw, frame.draw <= frame.callback,
              frame.callback <= frame.target, frame.refresh > 0 else { throw Issue.invalidFrameOrder }
        samples.append(Sample(name: name, serial: id, trial: trial, startNs: start,
                              dispatchNs: dispatched - start, drawNs: frame.draw - start,
                              callbackNs: frame.callback - start, visibleNs: frame.target - start,
                              refreshNs: frame.refresh, predictedNs: frame.predicted,
                              display: frame.trace, applyThread: applyThread,
                              pushReader: pushReader, calls: calls))
    }

    private func settled(_ model: Workspace, _ condition: () -> Bool) async throws {
        let limit = ContinuousClock.now + .seconds(20)
        while true {
            try check(model)
            if condition() { return }
            if ContinuousClock.now > limit { throw Issue.timeout }
            try await Task.sleep(for: .milliseconds(4))
        }
    }

    private static func random(_ state: inout UInt64) -> Double {
        state = state &* 6364136223846793005 &+ 1442695040888963407
        return Double((state >> 11) + 1) / 9_007_199_254_740_993.0
    }

    private func pause(_ model: Workspace) async throws -> UInt64 {
        if !sync {
            // Give tasks spawned by navigation a turn to enqueue their reads.
            try await Task.sleep(for: .milliseconds(4))
            try await settled(model) { !model.fetching && BenchmarkTiming.idle }
        }
        let delay = Int64(-log(Self.random(&seed)) * 30_000_000)
        let intended = BenchmarkTiming.now + UInt64(delay)
        try await Task.sleep(for: .nanoseconds(delay), tolerance: .zero)
        return intended
    }

    private func fill(_ model: Workspace, engine: MailEngine) async {
        do {
            while !stopping {
                let id = load.count.isMultiple(of: 2) ? "work" : "personal"
                let start = BenchmarkTiming.now
                var page: Load = try await engine.call(.init(op: "benchmarkBackfill", accountId: id), lane: .sync)
                let end = BenchmarkTiming.now
                guard !page.debugAssertions, page.accountId == id, page.messages == 12,
                      page.next == 25_000 + 12 * (1 + load.count / 2),
                      start <= page.commitStartNs, page.commitStartNs < page.commitEndNs,
                      page.commitEndNs <= end, page.commitEndNs - page.commitStartNs <= page.holdNs,
                      page.holdNs <= end - start, page.waitNs <= end - start - page.holdNs else {
                    throw Issue.invalidFixture
                }
                page.startNs = start
                page.endNs = end
                load.append(page)
                try await model.applyChanges()
                try await Task.sleep(for: .milliseconds(50 + Int(Self.random(&seedSync) * 101)))
            }
        } catch { loadError = true }
    }

    // First pages from spoke-bench ids --json. Older pages cannot displace them.
    // FNV-1a over each ordered thread identifier followed by a newline.
    private func validatePage(_ model: Workspace, query: String) throws {
        let expected: (Int, UInt64)
        switch query {
        case "": expected = (60, 0x5a037fd7f855c5e6)
        case "zephyrline": expected = smoke ? (2, 0x5fc843c7b488f64e) : (14, 0x9bce530d9cab07b2)
        case "update": expected = (60, 0xb215ad5cfed0c58e)
        case "subject:renewal": expected = (60, 0xee05a8b5aa633e0d)
        case "has:attachment": expected = (60, 0xe339b99f06979cce)
        case "obsidianlark": expected = (1, 0xcd01b70bcab73c0d)
        case "budget": expected = (60, 0x4e3d0fb9f24deb4f)
        default: throw Issue.invalidFixture
        }
        guard model.accountId == nil, model.query == query, model.rows.count == expected.0,
              model.more == (expected.0 == 60) else { throw Issue.wrongPage }
        var digest: UInt64 = 0xcbf29ce484222325
        for row in model.rows {
            guard row.threadId.hasPrefix(row.accountId + "-t") else { throw Issue.wrongPage }
            for byte in (row.threadId + "\n").utf8 { digest = (digest ^ UInt64(byte)) &* 0x100000001b3 }
        }
        guard digest == expected.1 else { throw Issue.wrongPage }
    }

    private func actions(_ model: Workspace, paged: Bool) async throws {
        let suffix = paged ? ".paged" : ""
        if paged {
            while model.rows.count < 200 {
                let count = model.rows.count
                guard model.more else { throw Issue.missingRow }
                model.loadMore(min(60, 200 - count))
                try await settled(model) { !model.fetching && model.rows.count > count }
            }
            guard model.rows.count == 200, model.accountId == nil else { throw Issue.wrongPage }
        } else {
            model.navigate(.inbox, account: "personal")
            try await settled(model) { !model.fetching }
        }
        guard let victim = model.rows.first(where: { $0.threadId == "personal-t000005" }) else {
            throw Issue.missingRow
        }
        let original = model.rows.map(\.id)
        model.benchmarkVictim = victim.id
        model.open(victim.id)
        try await settled(model) { model.messages.first?.threadId == victim.threadId }
        let previous = model.notice?.id
        try await measure(model, "archive" + suffix, target: .archived(previous, victim.id)) {
            SwipeCommand.archive.run(victim, in: model)
        }
        guard let receipt = model.notice?.receipt, model.undo.last == receipt,
              !model.rows.contains(where: { $0.id == victim.id }) else { throw Issue.noChange }
        try await measure(model, "undo" + suffix, target: .restored(victim.id)) { model.undoLast(receipt) }
        guard model.rows.map(\.id) == original, !model.undo.contains(receipt) else { throw Issue.noChange }
        model.benchmarkVictim = nil
    }

    /// Run after the timed actions. A background refresh or a change to
    /// one row must not collapse a longer inbox to the first Rust page.
    private func checkDeepSelection(_ model: Workspace) async throws {
        current = "deepSelection"
        try await settled(model) { !model.fetching && !model.rows.isEmpty }
        while model.rows.count < 240 {
            let count = model.rows.count
            guard model.more else { throw Issue.missingRow }
            model.loadMore()
            try await settled(model) { !model.fetching && model.rows.count > count }
        }
        let expected = model.rows.prefix(240).map(\.id)
        let key = expected[205]
        model.open(key)
        try await settled(model) { model.messages.first?.threadId == key.threadId }
        model.reload()
        try await settled(model) { !model.fetching }
        guard model.selection == key, model.rows.prefix(240).map(\.id) == expected,
              model.messages.first?.accountId == key.accountId,
              model.messages.first?.threadId == key.threadId else { throw Issue.wrongPage }
    }

    private func exercise(_ model: Workspace) async throws {
        let tasks = ["typical", "single", "medium", "long", "longest"]
        let searches = [("rare", "zephyrline"), ("common", "update"),
                        ("subject", "subject:renewal"), ("filter", "has:attachment"),
                        ("unique", "obsidianlark"), ("topic", "budget")]
        if sync { try await settled(model) { !load.isEmpty } }
        for index in -(smoke ? 2 : 10)..<rounds {
            trial = index
            let i = index < 0 ? index + (smoke ? 2 : 10) : index
            let ordinal = (i + 1) % tasks.count
            let mailbox = i.isMultiple(of: 2) ? "work" : "personal"
            let key = MailKey(accountId: mailbox, threadId: mailbox + "-t" + String(format: "%06d", ordinal))
            try await settled(model) { !model.fetching && !model.rows.isEmpty }
            try validatePage(model, query: "")
            guard let row = model.rows.first(where: { $0.id == key }),
                  row.count == [4, 1, 12, 40, 120][ordinal] else { throw Issue.missingRow }
            if model.selection == key {
                guard let other = model.rows.first(where: { $0.id != key }) else { throw Issue.missingRow }
                model.open(other.id)
                try await settled(model) { model.messages.first?.threadId == other.threadId }
            }
            try await measure(model, "thread." + tasks[ordinal], target: .message(key)) {
                #if os(iOS)
                model.open(key, showMobile: true)
                #else
                model.open(key)
                model.readSelection()
                #endif
            }
            guard model.selection == key, model.messages.count == row.count, model.threadFailure == nil,
                  let latest = model.messages.last(where: { $0.folder != "drafts" }) ?? model.messages.last,
                  !latest.body.isEmpty,
                  !latest.labels.contains("spoke:body-unavailable"),
                  model.messages.allSatisfy({ $0.threadId == key.threadId && $0.accountId == key.accountId }),
                  Set(model.messages.map(\.id)).count == row.count else { throw Issue.wrongMessage }
            model.readerPresented = false
            model.mobileThread = false
            #if os(iOS)
            try await Task.sleep(for: .milliseconds(550))
            #endif
            let (queryName, query) = searches[i % (smoke ? 2 : searches.count)]
            try await measure(model, "search." + queryName, target: .list(query)) { model.search(query) }
            try validatePage(model, query: query)
            try await measure(model, "list.inbox", target: .list("")) { model.search("") }
            try validatePage(model, query: "")

            // Keep outstanding prefix requests. Time from the scheduled last key.
            let word = "update"
            var next = BenchmarkTiming.now
            for length in 1..<word.count {
                model.search(String(word.prefix(length)))
                next += 35_000_000
                let now = BenchmarkTiming.now
                if now < next { try await Task.sleep(for: .nanoseconds(next - now), tolerance: .zero) }
            }
            try await measure(model, "typed.update", target: .list(word), from: next) { model.search(word) }
            try validatePage(model, query: word)
            model.search("")
            try await settled(model) { !model.fetching }
            try validatePage(model, query: "")
            if !smoke { try await actions(model, paged: true) }
            try await actions(model, paged: false)
            model.navigate(.inbox, account: nil)
        }
    }

    private func root() async throws -> URL {
        try await Task.detached {
            let base = try FileManager.default.url(for: .cachesDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
            let folder = base.appendingPathComponent("org.spoke.benchmark/v2", isDirectory: true)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            return folder
        }.value
    }

    private func seedStore(_ path: URL, key: String) async throws {
        let engine = try await MailEngine.open(directory: path, key: key)
        let seeded: SeedResult = try await engine.extensionCall(Seed(perAccount: perAccount), lane: .sync)
        await engine.shutdown()
        guard seeded.messages == perAccount * 2, seeded.pageSize == 12, !seeded.debugAssertions,
              BenchmarkTiming.valid else { throw Issue.invalidFixture }
        try await Task.detached {
            try JSONEncoder().encode(seeded).write(to: path.appendingPathComponent(".ready"), options: .atomic)
        }.value
    }

    private func finish(_ line: String, failure: Bool = false) {
        print(line)
        fflush(stdout)
        if failure { exit(EXIT_FAILURE) }
        #if os(macOS)
        NSApplication.shared.terminate(nil)
        #endif
    }

    private func requireReleaseBuild(debug: Bool) throws {
        #if DEBUG
        throw Issue.debugBuild
        #else
        if debug { throw Issue.debugBuild }
        #endif
    }

    func run(_ model: Workspace, started: UInt64) async {
        guard !ran else { return }
        ran = true
        let build = Bundle.main.object(forInfoDictionaryKey: "SpokeBenchmarkBuild") as? String ?? ""
        let fixture = Bundle.main.object(forInfoDictionaryKey: "SpokeBenchmarkFixture") as? String ?? ""
        var startHost = Host()
        var errorLabel: String?
        var path: URL?
        var report: URL?
        var first: UInt64 = 0
        var worker: Task<Void, Never>?
        let key = Data(repeating: 0x38, count: 32).base64EncodedString()
        do {
            try requireReleaseBuild(debug: _isDebugAssertConfiguration())
            guard [build, fixture].allSatisfy({ $0.count == 64 && $0.allSatisfy(\.isHexDigit) }) else {
                throw Issue.invalidFixture
            }
            let base = try await root()
            let name = "\(perAccount * 2)-\(scenario)-\(UUID().uuidString)"
            let golden = base.appendingPathComponent("golden-\(perAccount)-\(fixture)-\(build)", isDirectory: true)
            report = base.appendingPathComponent(name + ".json")
            let ready = golden.appendingPathComponent(".ready")
            if !FileManager.default.fileExists(atPath: ready.path) {
                let staging = base.appendingPathComponent("building-" + UUID().uuidString, isDirectory: true)
                try await seedStore(staging, key: key)
                try await Task.detached { try FileManager.default.moveItem(at: staging, to: golden) }.value
                result = "Seeded"
                finish("SPOKE_SEEDED " + golden.path)
                return
            }
            let copy = base.appendingPathComponent(name, isDirectory: true)
            let metadata = try await Task.detached {
                let metadata = try JSONDecoder().decode(SeedResult.self, from: Data(contentsOf: ready))
                try FileManager.default.copyItem(at: golden, to: copy)
                return metadata
            }.value
            path = copy
            guard !metadata.debugAssertions, metadata.messages == perAccount * 2, metadata.pageSize == 12 else {
                throw Issue.invalidFixture
            }
            #if os(macOS)
            // Wait until SwiftUI has attached its content window. Calling
            // activate during scene construction can leave mainWindow nil.
            current = "awaitContentWindow"
            try await settled(model) { NSApp.windows.contains { $0.canBecomeMain && $0.contentView != nil } }
            if let window = NSApp.windows.first(where: { $0.canBecomeMain && $0.contentView != nil }) {
                window.makeKeyAndOrderFront(nil)
            }
            NSApp.activate()
            #endif
            current = "awaitForeground"
            try await settled(model) { Window().ready }
            startHost = Host()
            baseline = startHost.window
            current = "storeToInbox"
            first = BenchmarkTiming.now
            let engine = try await MailEngine.open(directory: copy, key: key)
            model.engine = engine
            try await model.loadAccounts()
            guard model.isSample, model.accounts.map(\.id) == ["work", "personal"] else { throw Issue.invalidFixture }
            if sync { worker = Task { await self.fill(model, engine: engine) } }
            trial = -100
            try await measure(model, "storeToInbox", target: .list(""), from: first) {
                model.loading = false
                model.reload()
            }
            try validatePage(model, query: "")
            try await exercise(model)
            if !smoke { try await checkDeepSelection(model) }
            stopping = true
            await worker?.value
            try await settled(model) { !model.fetching && BenchmarkTiming.idle }
            guard Window() == baseline else { throw Issue.invalidWindow }
            if sync && load.count < rounds { throw Issue.loadStopped }
        } catch {
            errorLabel = current + "." + ((error as? Issue).map { String(describing: $0) } ?? "unavailable")
        }
        stopping = true
        await worker?.value
        if let engine = model.engine { await engine.shutdown() }
        var usage = rusage()
        getrusage(RUSAGE_SELF, &usage)
        let summary = Run(build: build, fixture: fixture, swiftDebug: _isDebugAssertConfiguration(),
                          rustDebug: false, appStartNs: started, storeOpenNs: first,
                          startHost: startHost, endHost: Host(), scenario: scenario,
                          messages: perAccount * 2, rounds: rounds, os: ProcessInfo.processInfo.operatingSystemVersionString,
                          peakRSSBytes: Int64(usage.ru_maxrss), raw: samples, backfill: load, failure: errorLabel)
        do {
            guard let report else { throw Issue.invalidFixture }
            let store = path
            try await Task.detached {
                let data = try JSONEncoder().encode(summary)
                try data.write(to: report, options: .atomic)
                if let store { try FileManager.default.removeItem(at: store) }
            }.value
            result = errorLabel ?? "Finished"
            if let errorLabel { finish("SPOKE_FAILED " + errorLabel + " " + report.path, failure: true) }
            else { finish("SPOKE_RUN " + report.path) }
        } catch {
            result = "Couldn’t save measurements"
            finish("SPOKE_FAILED " + (errorLabel ?? "save"), failure: true)
        }
    }
}
#endif
