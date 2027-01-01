import CryptoKit
import Foundation
import SpokeRust

private struct Reply<T: Decodable>: Decodable {
    let ok: Bool
    let data: T?
    let error: String?
    #if SPOKE_BENCHMARK
    let engineNs: UInt64?
    #endif
}

private struct Empty: Decodable, Sendable {}
private final class Cancellation: @unchecked Sendable {
    private let lock = NSLock()
    private var flag = false
    var cancelled: Bool { lock.withLock { flag } }
    func cancel() { lock.withLock { flag = true } }
}

/// Order work on the same mailbox between sync pages. A slow request in
/// one account must not delay searches and reader actions in another.
final class MailNetworkQueues: @unchecked Sendable {
    private let root = DispatchQueue(label: "org.spoke.refresh", qos: .utility, attributes: .concurrent)
    private let lock = NSLock()
    private var mailboxes: [String: DispatchQueue] = [:]

    func queue(for command: MailRequest?) -> DispatchQueue {
        guard let command, let id = command.accountId,
              ["sync", "syncStandard", "backgroundSync", "checkReplies", "remoteSearch", "loadMessage"].contains(command.op)
        else { return root }
        return lock.withLock {
            if let queue = mailboxes[id] { return queue }
            let queue = DispatchQueue(label: "org.spoke.mailbox", target: root)
            mailboxes[id] = queue
            return queue
        }
    }
}

/// All native calls and JSON conversion run on bounded worker queues. The engine
/// stays alive until the last outstanding continuation has returned.
final class MailEngine: @unchecked Sendable {
    enum Lane { case read, write, sync }
    private let handle: UInt64
    private let reads = DispatchQueue(label: "org.spoke.read", qos: .userInitiated)
    // The store gives the inbox and the open thread independent snapshots.
    // Keep an in-flight search or status poll off the path to a conversation.
    private let pages = DispatchQueue(label: "org.spoke.list", qos: .userInitiated)
    private let conversations = DispatchQueue(label: "org.spoke.thread", qos: .userInitiated)
    private let writes = DispatchQueue(label: "org.spoke.edit", qos: .userInitiated)
    private let network = MailNetworkQueues()
    private let lock = NSLock()
    private var next: UInt64 = 1

    private init(handle: UInt64) { self.handle = handle }
    deinit { let h = handle; DispatchQueue.global(qos: .utility).async { spoke_close(h) } }

    #if os(macOS)
    // Only the final quit decision can stop the delivery worker.
    func tryStopDelivery() -> Bool { spoke_try_stop_delivery(handle) == 1 }
    #endif

    // The caller must stop dispatching new work before closing. A second
    // close is harmless, and already running calls retain the Rust instance.
    func shutdown() async {
        let h = handle
        await Task.detached(priority: .utility) { spoke_close(h) }.value
    }

    static func open(directory: URL, key: String) async throws -> MailEngine {
        #if SPOKE_TEST_HOST || SPOKE_BENCHMARK || SPOKE_CALLBACK_PROBE
        try await open(directory: directory, key: key, connectedOnly: false)
        #else
        try await open(directory: directory, key: key, connectedOnly: true)
        #endif
    }

    #if os(iOS)
    /// A demo cannot reuse an existing store, even if a directory was left behind by a crash.
    static func openDemo(directory: URL) async throws -> MailEngine {
        try await Task.detached(priority: .userInitiated) {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
            do {
                let key = SymmetricKey(size: .bits256).withUnsafeBytes { Data($0).base64EncodedString() }
                return try await open(directory: directory, key: key, connectedOnly: false)
            } catch {
                try? FileManager.default.removeItem(at: directory)
                throw error
            }
        }.value
    }
    #endif

    private static func open(directory: URL, key: String, connectedOnly: Bool) async throws -> MailEngine {
        try await Task.detached(priority: .userInitiated) {
            #if SPOKE_CALLBACK_PROBE
            let expected = "spoke.v1.callback"
            #elseif SPOKE_BENCHMARK
            let expected = "spoke.v1.benchmark"
            #else
            let expected = "spoke.v1.mail"
            #endif
            guard let kind = spoke_build(), String(cString: kind) == expected else {
                throw MailFailure(code: "native")
            }
            let h = directory.path.withCString { path in
                key.withCString { secret in
                    connectedOnly ? spoke_open_connected(path, secret) : spoke_open(path, secret)
                }
            }
            guard h != 0 else { throw MailFailure(code: "storage") }
            return MailEngine(handle: h)
        }.value
    }

    /// Schedule a read before the main actor starts rendering the selection.
    /// This task inherits cancellation through its handle and keeps task-local
    /// diagnostics. Only delivery of the typed response needs the main actor.
    func read<T: Decodable & Sendable>(
        _ request: MailRequest,
        completion: @escaping @MainActor @Sendable (Result<T, Error>) -> Void
    ) -> Task<Void, Never> {
        read(after: nil, operation: { try await self.call(request) }, completion: completion)
    }

    func read(
        _ window: MailWindow, after deadline: ContinuousClock.Instant?, search: LocalSearchRead? = nil,
        completion: @escaping @MainActor @Sendable (Result<MailPage, Error>) -> Void
    ) -> Task<Void, Never> {
        read(after: deadline, operation: {
            let fetch: @Sendable (MailRequest) async throws -> MailPage = { try await self.call($0) }
            if let search { return try await search.load(window, fetch: fetch) }
            return try await window.load(fetch)
        }, completion: completion)
    }

    private func read<T: Sendable>(
        after deadline: ContinuousClock.Instant?,
        operation: @escaping @Sendable () async throws -> T,
        completion: @escaping @MainActor @Sendable (Result<T, Error>) -> Void
    ) -> Task<Void, Never> {
        Task(priority: .userInitiated) {
            let response: Result<T, Error>
            do {
                if let deadline, deadline > .now { try await Task.sleep(until: deadline, clock: .continuous) }
                try Task.checkCancellation()
                response = .success(try await operation())
            } catch { response = .failure(error) }
            await completion(response)
        }
    }

    func perform(_ command: MailRequest, lane: Lane = .write) async throws {
        let _: Empty? = try await send(command, lane: lane)
    }

    func call<T: Decodable & Sendable>(_ command: MailRequest, lane: Lane = .read) async throws -> T {
        guard let response: T = try await send(command, lane: lane) else { throw MailFailure(code: "invalid") }
        return response
    }

    func extensionCall<Q: Encodable & Sendable, T: Decodable & Sendable>(_ command: Q, lane: Lane = .read) async throws -> T {
        guard let response: T = try await send(command, lane: lane) else { throw MailFailure(code: "invalid") }
        return response
    }

    func extensionOptionalCall<Q: Encodable & Sendable, T: Decodable & Sendable>(_ command: Q, lane: Lane = .read) async throws -> T? {
        try await send(command, lane: lane)
    }

    func extensionPerform<Q: Encodable & Sendable>(_ command: Q, lane: Lane = .write) async throws {
        let _: Empty? = try await send(command, lane: lane)
    }

    private func send<Q: Encodable & Sendable, T: Decodable & Sendable>(_ command: Q, lane: Lane) async throws -> T? {
        let queue: DispatchQueue
        switch lane {
        case .read:
            switch (command as? MailRequest)?.op {
            case "thread", "contactMessages": queue = conversations
            case "list", "inboxCounts", "folderBadges": queue = pages
            default: queue = reads
            }
        case .write: queue = writes
        case .sync: queue = network.queue(for: command as? MailRequest)
        }
        let requestId = lock.withLock { let id = next; next &+= 1; return id }
        let token = Cancellation()
        #if SPOKE_BENCHMARK
        let sample = BenchmarkTiming.begin(command, lane: lane)
        defer { sample.leave() }
        #endif
        return try await withTaskCancellationHandler {
            try Task.checkCancellation()
            let result: T? = try await withCheckedThrowingContinuation { continuation in
                queue.async { [self] in
                    do {
                        #if SPOKE_BENCHMARK
                        let awake = DispatchTime.now().uptimeNanoseconds
                        #endif
                        if token.cancelled { throw CancellationError() }
                        var input = try JSONEncoder().encode(command)
                        input.append(0)
                        defer { input.resetBytes(in: input.startIndex..<input.endIndex) }
                        if token.cancelled { throw CancellationError() }
                        let ptr = input.withUnsafeBytes { bytes in
                            spoke_call(handle, requestId, bytes.bindMemory(to: CChar.self).baseAddress)
                        }
                        guard let ptr else { throw MailFailure(code: "internal") }
                        defer { spoke_free(ptr) }
                        if token.cancelled { throw CancellationError() }
                        let response = Data(bytesNoCopy: ptr, count: strlen(ptr), deallocator: .none)
                        let envelope = try JSONDecoder().decode(Reply<T>.self, from: response)
                        #if SPOKE_BENCHMARK
                        if envelope.ok { sample.finish(awake: awake, engine: envelope.engineNs) }
                        #endif
                        guard envelope.ok else {
                            if envelope.error == "cancelled" { throw CancellationError() }
                            throw MailFailure(code: envelope.error ?? "internal")
                        }
                        continuation.resume(returning: envelope.data)
                    } catch { continuation.resume(throwing: error) }
                }
            }
            try Task.checkCancellation()
            return result
        } onCancel: { [handle] in
            token.cancel()
            spoke_cancel(handle, requestId)
        }
    }
}
